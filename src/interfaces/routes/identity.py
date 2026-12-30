"""FastAPI endpoints for Sovereign Official Virtual ID Vault & Piper Voice Cloning."""

from __future__ import annotations

import base64
import os
from pathlib import Path
from typing import Any

import cv2
import numpy as np
from fastapi import APIRouter, HTTPException
from pydantic import BaseModel

from src.core.security.identity.virtual_id_vault import (
    OfficialVirtualIDVault,
    verify_provenance_manifest,
)
from src.intelligence.tts_service import TTSService
from src.intelligence.voice_cloning_pipeline import (
    SovereignVoiceRegistry,
    VoiceDatasetCurator,
    _validate_safe_slug,
    build_gcp_piper_training_plan,
)
from src.interfaces import api_state
from src.orchestrator.liveness_detector import ActiveChallengeManager, get_liveness_detector
from src.vision.biometric_encoders import FaceBiometricEncoder, VoiceprintEncoder

router = APIRouter()

_PROJECT_ROOT = Path(__file__).resolve().parents[3]
_DEFAULT_VAULT_DB = _PROJECT_ROOT / "static" / "virtual_id_vault" / "virtual_id_vault.db"
_DEFAULT_VOICES_DIR = _PROJECT_ROOT / "static" / "voices"
_ALLOWED_VOICE_IMPORT_DIRS = (_DEFAULT_VOICES_DIR, _PROJECT_ROOT / "models" / "voices")
_DEFAULT_VOICE_DATASETS_DIR = _PROJECT_ROOT / "data" / "voice_datasets"

_face_encoder = FaceBiometricEncoder()
_voice_encoder = VoiceprintEncoder()


def _resolve_confined_dataset_dir(base_dir: Path, speaker_name: str) -> Path:
    slug = _validate_safe_slug(speaker_name, "speaker_name")
    root = base_dir.resolve()
    candidate = (root / slug).resolve()
    if candidate == root or not candidate.is_relative_to(root):
        raise ValueError(f"Speaker dataset directory escaped root: {speaker_name!r}")
    return candidate


_MAX_IMAGE_B64_CHARS = 14_000_000
_MAX_DEPTH_B64_CHARS = 2_000_000
_MAX_AUDIO_B64_CHARS = 14_000_000


def get_vault() -> OfficialVirtualIDVault:
    vault = getattr(api_state, "virtual_id_vault", None)
    if vault is None:
        passphrase = os.environ.get("IMPRESSIONCORE_VAULT_PASSPHRASE") or None
        vault = OfficialVirtualIDVault(_DEFAULT_VAULT_DB, passphrase=passphrase)
        api_state.virtual_id_vault = vault
    return vault


def get_challenge_manager() -> ActiveChallengeManager:
    mgr = getattr(api_state, "active_challenge_manager", None)
    if mgr is None:
        mgr = ActiveChallengeManager()
        api_state.active_challenge_manager = mgr
    return mgr


def get_voice_registry() -> SovereignVoiceRegistry:
    reg = getattr(api_state, "voice_registry", None)
    if reg is None:
        reg = SovereignVoiceRegistry(_DEFAULT_VOICES_DIR, allowed_source_roots=_ALLOWED_VOICE_IMPORT_DIRS)
        api_state.voice_registry = reg
    return reg


def _decode_bgr_image(image_b64: str) -> np.ndarray:
    if len(image_b64) > _MAX_IMAGE_B64_CHARS:
        raise ValueError("image_b64 exceeds maximum allowed payload size")
    raw = image_b64.split(",", 1)[1] if "," in image_b64 else image_b64
    buf = np.frombuffer(base64.b64decode(raw), dtype=np.uint8)
    img = cv2.imdecode(buf, cv2.IMREAD_COLOR)
    if img is None:
        raise ValueError("Invalid base64 image payload")
    return img


def _decode_depth_array(depth_b64: str, shape: list[int] | None) -> np.ndarray:
    if len(depth_b64) > _MAX_DEPTH_B64_CHARS:
        raise ValueError("depth_b64 exceeds maximum allowed payload size")
    if not shape or len(shape) != 2:
        raise ValueError("depth_shape must be [height, width]")
    h, w = int(shape[0]), int(shape[1])
    if h <= 0 or w <= 0 or h * w > 2_000_000:
        raise ValueError("depth_shape dimensions out of allowed range")
    raw = base64.b64decode(depth_b64)
    arr = np.frombuffer(raw, dtype=np.uint16)
    expected = h * w
    if arr.size != expected:
        raise ValueError("depth buffer size mismatch")
    return arr.reshape(h, w)


def _decode_audio_pcm16(audio_pcm16_b64: str) -> bytes:
    if len(audio_pcm16_b64) > _MAX_AUDIO_B64_CHARS:
        raise ValueError("audio_pcm16_b64 exceeds maximum allowed payload size")
    return base64.b64decode(audio_pcm16_b64)


def _resolve_live_sensor_media() -> tuple[np.ndarray | None, np.ndarray | None]:
    """Read already-buffered RGB + raw Kinect depth from active vision without probing hardware."""
    triad = getattr(api_state, "triad_instance", None)
    vision = getattr(triad, "vision", None) if triad else None
    if vision is None or not bool(getattr(vision, "_is_running", False)):
        return None, None

    img = None
    if hasattr(vision, "get_frame"):
        candidate = vision.get_frame("98")
        if isinstance(candidate, np.ndarray) and candidate.ndim == 3 and candidate.shape[2] == 3:
            img = candidate
    if img is None and hasattr(vision, "capture_all_frames"):
        frames = vision.capture_all_frames() or {}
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
        img = candidate

    raw_depth = None
    lock = getattr(vision, "_lock", None)
    if lock is not None:
        with lock:
            depth_candidate = getattr(vision, "latest_raw_depth", None)
            if isinstance(depth_candidate, np.ndarray):
                raw_depth = depth_candidate
    else:
        depth_candidate = getattr(vision, "latest_raw_depth", None)
        if isinstance(depth_candidate, np.ndarray):
            raw_depth = depth_candidate

    return img, raw_depth


def _evaluate_liveness(
    *,
    image_b64: str | None,
    depth_b64: str | None,
    depth_shape: list[int] | None,
    bbox: list[int] | None,
    challenge_id: str | None,
    observed_poses: list[str] | None,
    spoken_transcript: str | None,
    audio_pcm16_b64: str | None = None,
    live_img: np.ndarray | None = None,
    live_depth: np.ndarray | None = None,
) -> tuple[bool, bool, str, np.ndarray | None]:
    """Evaluate liveness strictly from server-verified depth, challenge, or RGB image evidence."""
    img = _decode_bgr_image(image_b64) if image_b64 else live_img
    depth_arr = _decode_depth_array(depth_b64, depth_shape) if depth_b64 else live_depth

    if depth_arr is not None:
        if img is not None:
            h, w = img.shape[:2]
            roi = tuple(bbox) if bbox and len(bbox) == 4 else (0, 0, w, h)
            res = get_liveness_detector().check_liveness(img, roi, depth_frame=depth_arr)
            if res.depth_veto:
                return False, True, "kinect_3d_depth_veto", img
            return bool(res.is_live), False, "kinect_3d_depth_veto", img
        dh, dw = depth_arr.shape[:2]
        roi = tuple(bbox) if bbox and len(bbox) == 4 else (0, 0, dw, dh)
        score, _, veto, _ = get_liveness_detector().analyze_depth_surface(depth_arr, roi)
        if veto:
            return False, True, "kinect_3d_depth_veto", img
        return score >= 0.6, False, "kinect_3d_depth_veto", img

    if challenge_id:
        if img is None:
            return False, False, "active_challenge_requires_visual_media", None
        h, w = img.shape[:2]
        roi = tuple(bbox) if bbox and len(bbox) == 4 else (0, 0, w, h)
        passive = get_liveness_detector().check_liveness(img, roi)
        if not passive.is_live:
            return False, False, "active_challenge_failed_passive_rgb", img

        resolved_transcript = spoken_transcript
        if audio_pcm16_b64:
            pcm_bytes = _decode_audio_pcm16(audio_pcm16_b64)
            stt = getattr(api_state, "stt_service", None)
            if stt is not None and getattr(stt, "model_loaded", False) and hasattr(stt, "transcribe_pcm16"):
                stt_res = stt.transcribe_pcm16(pcm_bytes)
                resolved_transcript = stt_res.get("text") or ""
        chal_res = get_challenge_manager().verify_challenge(
            challenge_id,
            observed_poses=observed_poses,
            spoken_transcript=resolved_transcript,
        )
        if not chal_res["passed"]:
            return False, False, f"active_challenge:{chal_res['reason']}", img
        return True, False, "active_challenge", img

    if img is not None:
        h, w = img.shape[:2]
        roi = tuple(bbox) if bbox and len(bbox) == 4 else (0, 0, w, h)
        res = get_liveness_detector().check_liveness(img, roi)
        return bool(res.is_live), False, "rgb_passive_liveness", img

    return False, False, "unverified_raw_vector", None


class ChallengeRequest(BaseModel):
    subject_hint: str = "user"


class EnrollRequest(BaseModel):
    subject_name: str
    image_b64: str | None = None
    face_embedding: list[float] | None = None
    audio_pcm16_b64: str | None = None
    voiceprint: list[float] | None = None
    depth_b64: str | None = None
    depth_shape: list[int] | None = None
    bbox: list[int] | None = None
    challenge_id: str | None = None
    observed_poses: list[str] | None = None
    spoken_transcript: str | None = None
    liveness_passed: bool = False
    avatar_mesh_sha256: str | None = None
    voice_model_sha256: str | None = None
    uks_namespace: str = "default"
    use_live_sensor: bool = False


class VerifyRequest(BaseModel):
    did: str
    image_b64: str | None = None
    face_embedding: list[float] | None = None
    audio_pcm16_b64: str | None = None
    voiceprint: list[float] | None = None
    depth_b64: str | None = None
    depth_shape: list[int] | None = None
    bbox: list[int] | None = None
    challenge_id: str | None = None
    observed_poses: list[str] | None = None
    spoken_transcript: str | None = None
    liveness_passed: bool = False
    allow_single_factor_fallback: bool = False
    use_live_sensor: bool = False


class ManifestVerifyRequest(BaseModel):
    manifest: dict[str, Any]


class VoiceClipRequest(BaseModel):
    speaker_name: str = "sovereign_user"
    transcript: str
    audio_pcm16_b64: str
    sample_rate: int = 16000
    doa_deg: float | None = None
    target_doa_deg: float | None = None


class GCPPiperPlanRequest(BaseModel):
    project_id: str
    bucket_uri: str
    speaker_name: str = "sovereign_user"
    gpu_type: str = "nvidia-l4"
    zone: str = "us-central1-a"
    max_epochs: int = 250
    max_run_hours: int = 4


class ActivateVoiceRequest(BaseModel):
    voice_name: str
    onnx_path: str
    config_json_path: str
    did: str | None = None


@router.get("/v1/identity/status")
async def identity_and_voice_status() -> dict[str, Any]:
    vault = get_vault()
    reg = get_voice_registry()
    return {
        "status": "OK",
        "key_protection": vault.sealer.sealing_method,
        "face_encoder": _face_encoder.backend_name,
        "voice_encoder": _voice_encoder.backend_name,
        "identities": vault.list_identities(),
        "voice_cloning": reg.get_cloning_capabilities(),
        "registered_voices": reg.list_voices(),
    }


@router.post("/v1/identity/challenge")
async def issue_identity_challenge(req: ChallengeRequest | None = None) -> dict[str, Any]:
    payload = req or ChallengeRequest()
    return get_challenge_manager().issue_challenge(payload.subject_hint)


@router.post("/v1/identity/enroll")
async def enroll_virtual_id(req: EnrollRequest) -> dict[str, Any]:
    live_img, live_depth = _resolve_live_sensor_media() if req.use_live_sensor else (None, None)
    if req.use_live_sensor and not req.image_b64 and live_img is None:
        raise HTTPException(
            status_code=400,
            detail="Live vision capture is not active or has no buffered camera frame.",
        )

    try:
        liveness_ok, depth_veto, method, decoded_img = _evaluate_liveness(
            image_b64=req.image_b64,
            depth_b64=req.depth_b64,
            depth_shape=req.depth_shape,
            bbox=req.bbox,
            challenge_id=req.challenge_id,
            observed_poses=req.observed_poses,
            spoken_transcript=req.spoken_transcript,
            audio_pcm16_b64=req.audio_pcm16_b64,
            live_img=live_img,
            live_depth=live_depth,
        )
    except ValueError as exc:
        raise HTTPException(status_code=400, detail=str(exc)) from exc

    if depth_veto or not liveness_ok:
        raise HTTPException(
            status_code=403,
            detail=f"Liveness check rejected enrollment (method={method}, depth_veto={depth_veto})",
        )

    if decoded_img is None:
        raise HTTPException(status_code=400, detail="Provide image_b64 or active use_live_sensor (raw vectors disallowed)")
    face_vec = _face_encoder.encode(decoded_img, bbox=req.bbox)["embedding"]

    voice_vec = None
    if req.audio_pcm16_b64:
        try:
            voice_vec = _voice_encoder.encode_pcm16(_decode_audio_pcm16(req.audio_pcm16_b64))["embedding"]
        except ValueError as exc:
            raise HTTPException(status_code=400, detail=str(exc)) from exc

    try:
        return get_vault().enroll_identity(
            req.subject_name,
            face_embedding=face_vec,
            voiceprint=voice_vec,
            avatar_mesh_sha256=req.avatar_mesh_sha256,
            voice_model_sha256=req.voice_model_sha256,
            uks_namespace=req.uks_namespace,
            liveness_passed=liveness_ok,
            liveness_method=method,
            depth_veto=depth_veto,
        )
    except ValueError as exc:
        raise HTTPException(status_code=400, detail=str(exc)) from exc


@router.post("/v1/identity/verify")
async def verify_virtual_id(req: VerifyRequest) -> dict[str, Any]:
    live_img, live_depth = _resolve_live_sensor_media() if req.use_live_sensor else (None, None)
    if req.use_live_sensor and not req.image_b64 and live_img is None:
        raise HTTPException(
            status_code=400,
            detail="Live vision capture is not active or has no buffered camera frame.",
        )

    try:
        liveness_ok, depth_veto, method, decoded_img = _evaluate_liveness(
            image_b64=req.image_b64,
            depth_b64=req.depth_b64,
            depth_shape=req.depth_shape,
            bbox=req.bbox,
            challenge_id=req.challenge_id,
            observed_poses=req.observed_poses,
            spoken_transcript=req.spoken_transcript,
            audio_pcm16_b64=req.audio_pcm16_b64,
            live_img=live_img,
            live_depth=live_depth,
        )
    except ValueError as exc:
        raise HTTPException(status_code=400, detail=str(exc)) from exc

    face_vec = _face_encoder.encode(decoded_img, bbox=req.bbox)["embedding"] if decoded_img is not None else None

    voice_vec = None
    if req.audio_pcm16_b64:
        try:
            voice_vec = _voice_encoder.encode_pcm16(_decode_audio_pcm16(req.audio_pcm16_b64))["embedding"]
        except ValueError as exc:
            raise HTTPException(status_code=400, detail=str(exc)) from exc

    # Server policy unconditionally requires all enrolled biometric modalities (never trust client MFA downgrade).
    result = get_vault().verify_identity(
        req.did,
        face_embedding=face_vec,
        voiceprint=voice_vec,
        liveness_passed=liveness_ok,
        depth_veto=depth_veto,
        require_enrolled_modalities=True,
    )
    result["liveness_method"] = method
    return result


@router.post("/v1/identity/manifest/verify")
async def verify_manifest_endpoint(req: ManifestVerifyRequest) -> dict[str, Any]:
    return verify_provenance_manifest(req.manifest)


@router.delete("/v1/identity/{did}")
async def revoke_virtual_id(did: str) -> dict[str, Any]:
    if not get_vault().revoke_identity(did):
        raise HTTPException(status_code=404, detail="DID not found or already revoked")
    return {"status": "REVOKED", "did": did}


@router.post("/v1/voice/dataset/clip")
async def add_voice_dataset_clip(req: VoiceClipRequest) -> dict[str, Any]:
    try:
        pcm = _decode_audio_pcm16(req.audio_pcm16_b64)
        ds_dir = _resolve_confined_dataset_dir(_DEFAULT_VOICE_DATASETS_DIR, req.speaker_name)
        curator = VoiceDatasetCurator(ds_dir, speaker_name=req.speaker_name)
        return curator.add_clip(
            pcm,
            req.transcript,
            sample_rate=req.sample_rate,
            doa_deg=req.doa_deg,
            target_doa_deg=req.target_doa_deg,
        )
    except ValueError as exc:
        raise HTTPException(status_code=400, detail=str(exc)) from exc


@router.post("/v1/voice/gcp/plan")
async def generate_gcp_piper_plan(req: GCPPiperPlanRequest) -> dict[str, Any]:
    try:
        ds_dir = _resolve_confined_dataset_dir(_DEFAULT_VOICE_DATASETS_DIR, req.speaker_name)
        return build_gcp_piper_training_plan(
            project_id=req.project_id,
            bucket_uri=req.bucket_uri,
            speaker_name=req.speaker_name,
            dataset_dir=ds_dir,
            gpu_type=req.gpu_type,
            zone=req.zone,
            max_epochs=req.max_epochs,
            max_run_hours=req.max_run_hours,
        )
    except ValueError as exc:
        raise HTTPException(status_code=400, detail=str(exc)) from exc


@router.post("/v1/voice/activate")
async def activate_sovereign_voice(req: ActivateVoiceRequest) -> dict[str, Any]:
    reg = get_voice_registry()
    tts = api_state.tts_service or TTSService()
    api_state.tts_service = tts
    try:
        record = reg.validate_and_register_piper_voice(
            req.onnx_path,
            req.config_json_path,
            voice_name=req.voice_name,
        )
        activation = reg.activate_on_tts(tts, record)
        if req.did:
            get_vault().update_provenance_hashes(req.did, voice_model_sha256=record["sha256"])
        return {"status": "ACTIVATED", "voice": record, "tts": activation}
    except (ValueError, KeyError) as exc:
        raise HTTPException(status_code=400, detail=str(exc)) from exc
