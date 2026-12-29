"""Sovereign Official Virtual ID Vault (Windows DPAPI + AES-256-GCM + Ed25519 W3C DID)."""

from __future__ import annotations

import base64
import contextlib
import ctypes
import ctypes.wintypes
import hashlib
import json
import logging
import os
import sqlite3
import sys
import time
from collections.abc import Sequence
from pathlib import Path
from typing import Any

from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey, Ed25519PublicKey
from cryptography.hazmat.primitives.ciphers.aead import AESGCM
from cryptography.hazmat.primitives.kdf.pbkdf2 import PBKDF2HMAC

from src.vision.biometric_encoders import cosine_similarity

logger = logging.getLogger("ImpressionCore.VirtualIDVault")

_B58_ALPHABET = "123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz"
_DPAPI_ENTROPY = b"ImpressionCore.OfficialVirtualID.v1"
_CRYPTPROTECT_UI_FORBIDDEN = 0x01


def _b58encode(raw: bytes) -> str:
    """Encode raw bytes in canonical Base58btc (Bitcoin alphabet)."""
    num = int.from_bytes(raw, "big")
    chars: list[str] = []
    while num > 0:
        num, rem = divmod(num, 58)
        chars.append(_B58_ALPHABET[rem])
    pad = 0
    for b in raw:
        if b == 0:
            pad += 1
        else:
            break
    return ("1" * pad) + "".join(reversed(chars))


def _canonical_manifest_bytes(manifest: dict[str, Any]) -> bytes:
    """Deterministic JSON encoding of manifest payload omitting `signature_ed25519_b64`."""
    signable = {k: v for k, v in manifest.items() if k != "signature_ed25519_b64"}
    return json.dumps(signable, sort_keys=True, separators=(",", ":")).encode("utf-8")


def _did_from_public_key(pub_key: Ed25519PublicKey) -> tuple[str, bytes]:
    raw_pub = pub_key.public_bytes(
        encoding=serialization.Encoding.Raw,
        format=serialization.PublicFormat.Raw,
    )
    multicodec_pub = b"\xed\x01" + raw_pub
    return f"did:key:z{_b58encode(multicodec_pub)}", raw_pub


def verify_provenance_manifest(manifest: dict[str, Any]) -> dict[str, Any]:
    """Cryptographically verify a signed Official Virtual ID provenance manifest."""
    try:
        did = str(manifest.get("did") or "")
        pub_b64 = str(manifest.get("public_key_b64") or "")
        sig_b64 = str(manifest.get("signature_ed25519_b64") or "")
        if not (did and pub_b64 and sig_b64):
            return {"valid": False, "reason": "missing_signature_or_key"}

        raw_pub = base64.b64decode(pub_b64.encode("ascii"))
        sig = base64.b64decode(sig_b64.encode("ascii"))
        pub_key = Ed25519PublicKey.from_public_bytes(raw_pub)
        expected_did, _ = _did_from_public_key(pub_key)
        if did != expected_did:
            return {"valid": False, "reason": "did_public_key_mismatch"}

        pub_key.verify(sig, _canonical_manifest_bytes(manifest))
        return {"valid": True, "did": did, "reason": "signature_verified"}
    except Exception as exc:
        return {"valid": False, "reason": f"invalid_signature: {type(exc).__name__}"}


class _DATA_BLOB(ctypes.Structure):
    _fields_ = [
        ("cbData", ctypes.wintypes.DWORD),
        ("pbData", ctypes.POINTER(ctypes.c_ubyte)),
    ]


class WindowsDPAPISealer:
    """Seals secret key material via Win32 CryptProtectData (or PBKDF2+AESGCM passphrase fallback)."""

    def __init__(self, passphrase: str | None = None) -> None:
        self._passphrase = passphrase
        self.dpapi_available = (
            passphrase is None
            and sys.platform == "win32"
            and hasattr(ctypes, "windll")
            and hasattr(ctypes.windll, "crypt32")
            and hasattr(ctypes.windll, "kernel32")
        )
        if not self.dpapi_available and not passphrase:
            raise RuntimeError("Windows DPAPI unavailable and no vault passphrase supplied; failing closed.")

        if self.dpapi_available:
            self._crypt32 = ctypes.windll.crypt32
            self._kernel32 = ctypes.windll.kernel32
            self._crypt32.CryptProtectData.argtypes = [
                ctypes.POINTER(_DATA_BLOB),
                ctypes.wintypes.LPCWSTR,
                ctypes.POINTER(_DATA_BLOB),
                ctypes.c_void_p,
                ctypes.c_void_p,
                ctypes.wintypes.DWORD,
                ctypes.POINTER(_DATA_BLOB),
            ]
            self._crypt32.CryptProtectData.restype = ctypes.wintypes.BOOL
            self._crypt32.CryptUnprotectData.argtypes = [
                ctypes.POINTER(_DATA_BLOB),
                ctypes.c_void_p,
                ctypes.POINTER(_DATA_BLOB),
                ctypes.c_void_p,
                ctypes.c_void_p,
                ctypes.wintypes.DWORD,
                ctypes.POINTER(_DATA_BLOB),
            ]
            self._crypt32.CryptUnprotectData.restype = ctypes.wintypes.BOOL
            self._kernel32.LocalFree.argtypes = [ctypes.c_void_p]
            self._kernel32.LocalFree.restype = ctypes.c_void_p

    @property
    def sealing_method(self) -> str:
        return "windows_dpapi" if self.dpapi_available else "passphrase_pbkdf2_aesgcm"

    @staticmethod
    def _to_blob(data: bytes) -> tuple[_DATA_BLOB, ctypes.Array[ctypes.c_ubyte]]:
        buf = (ctypes.c_ubyte * len(data)).from_buffer_copy(data)
        return _DATA_BLOB(len(data), buf), buf

    def protect(self, plaintext: bytes) -> bytes:
        if self.dpapi_available:
            in_blob, _buf1 = self._to_blob(plaintext)
            ent_blob, _buf2 = self._to_blob(_DPAPI_ENTROPY)
            out_blob = _DATA_BLOB()
            ok = self._crypt32.CryptProtectData(
                ctypes.byref(in_blob),
                "ImpressionCoreVirtualID",
                ctypes.byref(ent_blob),
                None,
                None,
                _CRYPTPROTECT_UI_FORBIDDEN,
                ctypes.byref(out_blob),
            )
            if not ok:
                raise OSError(f"CryptProtectData failed (winerror={ctypes.GetLastError()})")
            try:
                return ctypes.string_at(out_blob.pbData, out_blob.cbData)
            finally:
                if out_blob.pbData:
                    self._kernel32.LocalFree(out_blob.pbData)

        salt = os.urandom(16)
        nonce = os.urandom(12)
        key = self._derive_passphrase_key(salt)
        ct = AESGCM(key).encrypt(nonce, plaintext, _DPAPI_ENTROPY)
        return b"ICPP" + salt + nonce + ct

    def unprotect(self, protected: bytes) -> bytes:
        if self.dpapi_available and not protected.startswith(b"ICPP"):
            in_blob, _buf1 = self._to_blob(protected)
            ent_blob, _buf2 = self._to_blob(_DPAPI_ENTROPY)
            out_blob = _DATA_BLOB()
            ok = self._crypt32.CryptUnprotectData(
                ctypes.byref(in_blob),
                None,
                ctypes.byref(ent_blob),
                None,
                None,
                _CRYPTPROTECT_UI_FORBIDDEN,
                ctypes.byref(out_blob),
            )
            if not ok:
                raise OSError(f"CryptUnprotectData failed (winerror={ctypes.GetLastError()})")
            try:
                return ctypes.string_at(out_blob.pbData, out_blob.cbData)
            finally:
                if out_blob.pbData:
                    self._kernel32.LocalFree(out_blob.pbData)

        if not protected.startswith(b"ICPP") or len(protected) < 48:
            raise ValueError("Invalid sealed blob format")
        salt = protected[4:20]
        nonce = protected[20:32]
        ct = protected[32:]
        key = self._derive_passphrase_key(salt)
        return AESGCM(key).decrypt(nonce, ct, _DPAPI_ENTROPY)

    def _derive_passphrase_key(self, salt: bytes) -> bytes:
        kdf = PBKDF2HMAC(
            algorithm=hashes.SHA256(),
            length=32,
            salt=salt,
            iterations=200_000,
        )
        return kdf.derive((self._passphrase or "").encode("utf-8"))


class OfficialVirtualIDVault:
    """Encrypted SQLite vault binding W3C `did:key` manifests, DPAPI keys, and biometric templates."""

    def __init__(
        self,
        db_path: Path | str,
        *,
        passphrase: str | None = None,
    ) -> None:
        self.db_path = Path(db_path).resolve()
        self.db_path.parent.mkdir(parents=True, exist_ok=True)
        self.sealer = WindowsDPAPISealer(passphrase=passphrase)
        self._init_schema_and_master_key()

    def _connect(self) -> sqlite3.Connection:
        return sqlite3.connect(str(self.db_path))

    def _init_schema_and_master_key(self) -> None:
        with contextlib.closing(self._connect()) as conn:
            conn.execute(
                """
                CREATE TABLE IF NOT EXISTS vault_meta (
                    id INTEGER PRIMARY KEY CHECK (id = 1),
                    master_key_sealed BLOB NOT NULL,
                    sealing_method TEXT NOT NULL,
                    created_at REAL NOT NULL
                )
                """
            )
            conn.execute(
                """
                CREATE TABLE IF NOT EXISTS identities (
                    did TEXT PRIMARY KEY,
                    subject_name TEXT NOT NULL,
                    public_key_b64 TEXT NOT NULL,
                    private_key_nonce BLOB NOT NULL,
                    private_key_ciphertext BLOB NOT NULL,
                    template_nonce BLOB NOT NULL,
                    template_ciphertext BLOB NOT NULL,
                    manifest_json TEXT NOT NULL,
                    created_at REAL NOT NULL,
                    updated_at REAL NOT NULL,
                    revoked INTEGER NOT NULL DEFAULT 0
                )
                """
            )
            row = conn.execute("SELECT master_key_sealed FROM vault_meta WHERE id = 1").fetchone()
            if row is None:
                master_key = AESGCM.generate_key(bit_length=256)
                sealed = self.sealer.protect(master_key)
                conn.execute(
                    "INSERT INTO vault_meta (id, master_key_sealed, sealing_method, created_at) VALUES (1, ?, ?, ?)",
                    (sqlite3.Binary(sealed), self.sealer.sealing_method, time.time()),
                )
            conn.commit()

    def _get_master_key(self) -> bytes:
        with contextlib.closing(self._connect()) as conn:
            row = conn.execute("SELECT master_key_sealed FROM vault_meta WHERE id = 1").fetchone()
        if row is None:
            raise RuntimeError("Vault master key missing")
        return self.sealer.unprotect(bytes(row[0]))

    def enroll_identity(
        self,
        subject_name: str,
        *,
        face_embedding: Sequence[float],
        voiceprint: Sequence[float] | None = None,
        avatar_mesh_sha256: str | None = None,
        voice_model_sha256: str | None = None,
        uks_namespace: str = "default",
        liveness_passed: bool = True,
        liveness_method: str = "kinect_3d_depth_veto",
        depth_veto: bool = False,
    ) -> dict[str, Any]:
        """Enroll a sovereign Virtual ID only if liveness passes without 3D depth veto."""
        if depth_veto:
            raise ValueError("Enrollment blocked by 3D depth anti-spoofing veto")
        if not liveness_passed:
            raise ValueError("Enrollment requires verified liveness before credential issuance")
        clean_name = (subject_name or "").strip()
        if not clean_name:
            raise ValueError("subject_name must not be empty")
        face_vec = [float(x) for x in face_embedding]
        if len(face_vec) < 64:
            raise ValueError("face_embedding dimensionality too small")

        voice_vec = [float(x) for x in voiceprint] if voiceprint is not None else None
        master_key = self._get_master_key()
        aes = AESGCM(master_key)

        priv_key = Ed25519PrivateKey.generate()
        pub_key = priv_key.public_key()
        did, raw_pub = _did_from_public_key(pub_key)
        raw_priv = priv_key.private_bytes(
            encoding=serialization.Encoding.Raw,
            format=serialization.PrivateFormat.Raw,
            encryption_algorithm=serialization.NoEncryption(),
        )
        pub_b64 = base64.b64encode(raw_pub).decode("ascii")

        now = time.time()
        template_payload = {
            "face_embedding": face_vec,
            "voiceprint": voice_vec,
            "uks_namespace": uks_namespace,
            "enrolled_at": now,
        }
        template_bytes = json.dumps(template_payload, separators=(",", ":")).encode("utf-8")
        biometric_sha256 = hashlib.sha256(template_bytes).hexdigest()

        t_nonce = os.urandom(12)
        t_ct = aes.encrypt(t_nonce, template_bytes, f"{did}:biometrics:v1".encode())

        k_nonce = os.urandom(12)
        k_ct = aes.encrypt(k_nonce, raw_priv, f"{did}:ed25519:v1".encode())

        manifest: dict[str, Any] = {
            "schema_version": "impressioncore.virtual_id.v1",
            "did": did,
            "subject_name": clean_name,
            "public_key_b64": pub_b64,
            "biometric_commitment_sha256": biometric_sha256,
            "avatar_mesh_sha256": avatar_mesh_sha256,
            "voice_model_sha256": voice_model_sha256,
            "uks_namespace": uks_namespace,
            "liveness_method": liveness_method,
            "key_protection": self.sealer.sealing_method,
            "issued_at": now,
            "updated_at": now,
        }
        sig = priv_key.sign(_canonical_manifest_bytes(manifest))
        manifest["signature_ed25519_b64"] = base64.b64encode(sig).decode("ascii")

        with contextlib.closing(self._connect()) as conn:
            conn.execute(
                """
                INSERT INTO identities (
                    did, subject_name, public_key_b64,
                    private_key_nonce, private_key_ciphertext,
                    template_nonce, template_ciphertext,
                    manifest_json, created_at, updated_at, revoked
                ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 0)
                """,
                (
                    did,
                    clean_name,
                    pub_b64,
                    sqlite3.Binary(k_nonce),
                    sqlite3.Binary(k_ct),
                    sqlite3.Binary(t_nonce),
                    sqlite3.Binary(t_ct),
                    json.dumps(manifest),
                    now,
                    now,
                ),
            )
            conn.commit()

        return {"status": "ENROLLED", "did": did, "manifest": manifest}

    def verify_identity(
        self,
        did: str,
        *,
        face_embedding: Sequence[float] | None = None,
        voiceprint: Sequence[float] | None = None,
        liveness_passed: bool = True,
        depth_veto: bool = False,
        face_threshold: float = 0.72,
        voice_threshold: float = 0.70,
        require_enrolled_modalities: bool = True,
    ) -> dict[str, Any]:
        """Decrypt stored templates in-memory only and verify biometrics + liveness."""
        if depth_veto:
            return {"verified": False, "did": did, "reason": "depth_anti_spoofing_veto", "assurance_tier": "none"}
        if not liveness_passed:
            return {"verified": False, "did": did, "reason": "liveness_failed", "assurance_tier": "none"}

        with contextlib.closing(self._connect()) as conn:
            row = conn.execute(
                """
                SELECT template_nonce, template_ciphertext, manifest_json, revoked
                FROM identities WHERE did = ?
                """,
                (did,),
            ).fetchone()
        if row is None:
            return {"verified": False, "did": did, "reason": "unknown_did", "assurance_tier": "none"}
        if int(row[3]) != 0:
            return {"verified": False, "did": did, "reason": "identity_revoked", "assurance_tier": "none"}

        manifest = json.loads(row[2])
        manifest_check = verify_provenance_manifest(manifest)
        if not manifest_check["valid"]:
            return {"verified": False, "did": did, "reason": manifest_check["reason"], "assurance_tier": "none"}

        master_key = self._get_master_key()
        plaintext = AESGCM(master_key).decrypt(
            bytes(row[0]),
            bytes(row[1]),
            f"{did}:biometrics:v1".encode(),
        )
        stored = json.loads(plaintext.decode("utf-8"))
        has_stored_face = stored.get("face_embedding") is not None
        has_stored_voice = stored.get("voiceprint") is not None

        if require_enrolled_modalities:
            if has_stored_face and face_embedding is None:
                return {
                    "verified": False,
                    "did": did,
                    "subject_name": manifest.get("subject_name"),
                    "reason": "missing_enrolled_face",
                    "assurance_tier": "none",
                }
            if has_stored_voice and voiceprint is None:
                return {
                    "verified": False,
                    "did": did,
                    "subject_name": manifest.get("subject_name"),
                    "reason": "missing_enrolled_voiceprint",
                    "assurance_tier": "none",
                }

        face_score = None
        face_ok = True
        if face_embedding is not None and has_stored_face:
            face_score = cosine_similarity(face_embedding, stored["face_embedding"])
            face_ok = face_score >= face_threshold

        voice_score = None
        voice_ok = True
        if voiceprint is not None and has_stored_voice:
            voice_score = cosine_similarity(voiceprint, stored["voiceprint"])
            voice_ok = voice_score >= voice_threshold

        verified = bool((face_embedding is not None or voiceprint is not None) and face_ok and voice_ok)
        if verified:
            if face_embedding is not None and voiceprint is not None and has_stored_voice:
                assurance_tier = "sovereign_multimodal"
            elif face_embedding is not None:
                assurance_tier = "standard_visual"
            else:
                assurance_tier = "standard_voice"
        else:
            assurance_tier = "none"

        reason = "verified" if verified else ("face_mismatch" if not face_ok else "voice_mismatch")
        return {
            "verified": verified,
            "did": did,
            "subject_name": manifest.get("subject_name"),
            "face_similarity": round(face_score, 4) if face_score is not None else None,
            "voice_similarity": round(voice_score, 4) if voice_score is not None else None,
            "assurance_tier": assurance_tier,
            "reason": reason,
        }

    def update_provenance_hashes(
        self,
        did: str,
        *,
        avatar_mesh_sha256: str | None = None,
        voice_model_sha256: str | None = None,
    ) -> dict[str, Any]:
        """Bind updated avatar 3D mesh or Piper voice checkpoint hash and re-sign manifest."""
        with contextlib.closing(self._connect()) as conn:
            row = conn.execute(
                """
                SELECT private_key_nonce, private_key_ciphertext, manifest_json, revoked
                FROM identities WHERE did = ?
                """,
                (did,),
            ).fetchone()
            if row is None:
                raise KeyError(f"Unknown DID: {did}")
            if int(row[3]) != 0:
                raise ValueError(f"Cannot update revoked DID: {did}")

            master_key = self._get_master_key()
            raw_priv = AESGCM(master_key).decrypt(
                bytes(row[0]),
                bytes(row[1]),
                f"{did}:ed25519:v1".encode(),
            )
            priv_key = Ed25519PrivateKey.from_private_bytes(raw_priv)
            manifest = json.loads(row[2])
            if avatar_mesh_sha256 is not None:
                manifest["avatar_mesh_sha256"] = avatar_mesh_sha256
            if voice_model_sha256 is not None:
                manifest["voice_model_sha256"] = voice_model_sha256
            now = time.time()
            manifest["updated_at"] = now
            sig = priv_key.sign(_canonical_manifest_bytes(manifest))
            manifest["signature_ed25519_b64"] = base64.b64encode(sig).decode("ascii")

            conn.execute(
                "UPDATE identities SET manifest_json = ?, updated_at = ? WHERE did = ?",
                (json.dumps(manifest), now, did),
            )
            conn.commit()
        return manifest

    def get_manifest(self, did: str) -> dict[str, Any] | None:
        with contextlib.closing(self._connect()) as conn:
            row = conn.execute(
                "SELECT manifest_json, revoked FROM identities WHERE did = ?",
                (did,),
            ).fetchone()
        if row is None or int(row[1]) != 0:
            return None
        return json.loads(row[0])

    def list_identities(self) -> list[dict[str, Any]]:
        with contextlib.closing(self._connect()) as conn:
            rows = conn.execute(
                "SELECT did, subject_name, created_at, updated_at, revoked FROM identities ORDER BY created_at ASC"
            ).fetchall()
        return [
            {
                "did": r[0],
                "subject_name": r[1],
                "created_at": r[2],
                "updated_at": r[3],
                "revoked": bool(r[4]),
            }
            for r in rows
        ]

    def revoke_identity(self, did: str) -> bool:
        """Law 6 right-to-erasure: scrub encrypted biometric & private key material cleanly."""
        with contextlib.closing(self._connect()) as conn:
            cur = conn.execute(
                """
                UPDATE identities
                SET private_key_nonce = ?, private_key_ciphertext = ?,
                    template_nonce = ?, template_ciphertext = ?,
                    manifest_json = ?, revoked = 1, updated_at = ?
                WHERE did = ? AND revoked = 0
                """,
                (b"", b"", b"", b"", "{}", time.time(), did),
            )
            conn.commit()
            return cur.rowcount > 0
