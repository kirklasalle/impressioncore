//! Shared Sovereign Official Virtual ID SQLite Vault (NOV-04)
//! Byte-for-byte wire-compatible with Python `src/core/security/identity/virtual_id_vault.py`:
//! - Windows DPAPI sealed 256-bit master key (`vault_meta`, entropy `ImpressionCore.OfficialVirtualID.v1`)
//! - AES-256-GCM encrypted biometric templates (AAD `{did}:biometrics:v1`) & Ed25519 private keys (AAD `{did}:ed25519:v1`)
//! - W3C `did:key:z...` (Base58btc of `0xed 0x01 || pubkey`) + canonical sorted-JSON Ed25519 provenance manifests
//! - Zero plaintext biometrics or private keys ever touch disk.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Key, Nonce};
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine as _;
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use rand_core::{OsRng, RngCore};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use crate::{cosine_similarity, dpapi_protect, dpapi_unprotect};

const B58_ALPHABET: &[u8; 58] = b"123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";

fn b58_encode(raw: &[u8]) -> String {
    let mut digits: Vec<u8> = vec![0];
    for &byte in raw {
        let mut carry = byte as u32;
        for d in &mut digits {
            carry += (*d as u32) << 8;
            *d = (carry % 58) as u8;
            carry /= 58;
        }
        while carry > 0 {
            digits.push((carry % 58) as u8);
            carry /= 58;
        }
    }
    let leading_zeros = raw.iter().take_while(|&&b| b == 0).count();
    let mut out = String::with_capacity(leading_zeros + digits.len());
    for _ in 0..leading_zeros {
        out.push('1');
    }
    for &d in digits.iter().rev() {
        if out.len() == leading_zeros && d == 0 && digits.len() == 1 && leading_zeros == raw.len() {
            break;
        }
        out.push(B58_ALPHABET[d as usize] as char);
    }
    out
}

pub fn did_from_public_key_bytes(raw_pub: &[u8; 32]) -> String {
    let mut multicodec = [0u8; 34];
    multicodec[0] = 0xed;
    multicodec[1] = 0x01;
    multicodec[2..].copy_from_slice(raw_pub);
    format!("did:key:z{}", b58_encode(&multicodec))
}

fn canonical_manifest_bytes(manifest: &Value) -> Result<Vec<u8>, String> {
    let obj = manifest
        .as_object()
        .ok_or_else(|| "Manifest is not a JSON object".to_string())?;
    let mut signable = Map::new();
    for (k, v) in obj {
        if k != "signature_ed25519_b64" {
            signable.insert(k.clone(), v.clone());
        }
    }
    serde_json::to_vec(&Value::Object(signable)).map_err(|e| e.to_string())
}

pub fn verify_provenance_manifest(manifest: &Value) -> Result<String, String> {
    let did = manifest
        .get("did")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "missing_signature_or_key".to_string())?;
    let pub_b64 = manifest
        .get("public_key_b64")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "missing_signature_or_key".to_string())?;
    let sig_b64 = manifest
        .get("signature_ed25519_b64")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "missing_signature_or_key".to_string())?;

    let pub_bytes = B64
        .decode(pub_b64)
        .map_err(|e| format!("invalid_public_key_b64: {e}"))?;
    let pub_arr: [u8; 32] = pub_bytes
        .try_into()
        .map_err(|_| "invalid_public_key_len".to_string())?;
    let expected_did = did_from_public_key_bytes(&pub_arr);
    if did != expected_did {
        return Err("did_public_key_mismatch".to_string());
    }

    let sig_bytes = B64
        .decode(sig_b64)
        .map_err(|e| format!("invalid_signature_b64: {e}"))?;
    let sig_arr: [u8; 64] = sig_bytes
        .try_into()
        .map_err(|_| "invalid_signature_len".to_string())?;
    let vk = VerifyingKey::from_bytes(&pub_arr).map_err(|e| format!("invalid_ed25519_key: {e}"))?;
    let sig = Signature::from_bytes(&sig_arr);
    let canonical = canonical_manifest_bytes(manifest)?;
    vk.verify(&canonical, &sig)
        .map_err(|_| "invalid_signature".to_string())?;
    Ok(did.to_string())
}

fn unix_secs_u64() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn sha256_hex(data: &[u8]) -> String {
    let digest = Sha256::digest(data);
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

#[derive(Clone, Debug)]
pub struct VaultIdentitySummary {
    pub did: String,
    pub subject_name: String,
    pub revoked: bool,
}

#[derive(Clone, Debug)]
pub struct VaultVerificationResult {
    pub verified: bool,
    pub did: String,
    pub subject_name: Option<String>,
    pub face_similarity: Option<f32>,
    pub voice_similarity: Option<f32>,
    pub assurance_tier: String,
    pub reason: String,
}

pub struct SharedVirtualIdVault {
    pub db_path: PathBuf,
}

impl SharedVirtualIdVault {
    pub fn default_db_path(repo_root: &Path) -> PathBuf {
        repo_root
            .join("static")
            .join("virtual_id_vault")
            .join("virtual_id_vault.db")
    }

    /// Open (or initialize) a shared DPAPI + AES-256-GCM SQLite vault compatible with Python.
    pub fn open_or_create(db_path: &Path) -> Result<Self, String> {
        if let Some(parent) = db_path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("Failed creating vault directory: {e}"))?;
        }
        let vault = Self {
            db_path: db_path.to_path_buf(),
        };
        vault.init_schema_and_master_key()?;
        Ok(vault)
    }

    fn connect(&self) -> Result<Connection, String> {
        Connection::open(&self.db_path).map_err(|e| format!("SQLite open failed: {e}"))
    }

    fn init_schema_and_master_key(&self) -> Result<(), String> {
        let conn = self.connect()?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS vault_meta (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                master_key_sealed BLOB NOT NULL,
                sealing_method TEXT NOT NULL,
                created_at REAL NOT NULL
            );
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
            );",
        )
        .map_err(|e| format!("Vault schema init failed: {e}"))?;

        let existing: Option<Vec<u8>> = conn
            .query_row(
                "SELECT master_key_sealed FROM vault_meta WHERE id = 1",
                [],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| format!("Vault meta query failed: {e}"))?;

        if existing.is_none() {
            let mut master_key = [0u8; 32];
            OsRng.fill_bytes(&mut master_key);
            let sealed = dpapi_protect(&master_key)?;
            let now = unix_secs_u64() as f64;
            conn.execute(
                "INSERT INTO vault_meta (id, master_key_sealed, sealing_method, created_at) VALUES (1, ?1, ?2, ?3)",
                params![sealed, "windows_dpapi", now],
            )
            .map_err(|e| format!("Vault master key insert failed: {e}"))?;
        }
        Ok(())
    }

    fn unseal_master_key(&self, conn: &Connection) -> Result<[u8; 32], String> {
        let (sealed, method): (Vec<u8>, String) = conn
            .query_row(
                "SELECT master_key_sealed, sealing_method FROM vault_meta WHERE id = 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .map_err(|e| format!("Vault master key missing: {e}"))?;
        if method != "windows_dpapi" || sealed.starts_with(b"ICPP") {
            return Err(format!(
                "Vault sealing_method '{method}' requires passphrase sealer (native vault requires windows_dpapi)"
            ));
        }
        let plain = dpapi_unprotect(&sealed)?;
        plain
            .try_into()
            .map_err(|_| "Unsealed master key is not 32 bytes".to_string())
    }

    pub fn list_identities(&self) -> Result<Vec<VaultIdentitySummary>, String> {
        let conn = self.connect()?;
        let mut stmt = conn
            .prepare("SELECT did, subject_name, revoked FROM identities ORDER BY created_at ASC")
            .map_err(|e| format!("list_identities prepare failed: {e}"))?;
        let rows = stmt
            .query_map([], |row| {
                let rev: i64 = row.get(2)?;
                Ok(VaultIdentitySummary {
                    did: row.get(0)?,
                    subject_name: row.get(1)?,
                    revoked: rev != 0,
                })
            })
            .map_err(|e| format!("list_identities query failed: {e}"))?;
        let mut out = Vec::new();
        for item in rows {
            out.push(item.map_err(|e| format!("row decode failed: {e}"))?);
        }
        Ok(out)
    }

    /// Enroll a new sovereign W3C `did:key` Virtual ID into the shared encrypted SQLite vault.
    pub fn enroll_identity(
        &self,
        subject_name: &str,
        face_embedding: &[f32],
        voiceprint: Option<&[f32]>,
        liveness_method: &str,
    ) -> Result<(String, Value), String> {
        let clean_name = subject_name.trim();
        if clean_name.is_empty() {
            return Err("subject_name must not be empty".to_string());
        }
        if face_embedding.len() < 64 {
            return Err("face_embedding dimensionality too small".to_string());
        }

        let conn = self.connect()?;
        let master_key = self.unseal_master_key(&conn)?;
        let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&master_key));

        let signing_key = SigningKey::generate(&mut OsRng);
        let raw_priv = signing_key.to_bytes();
        let raw_pub = signing_key.verifying_key().to_bytes();
        let did = did_from_public_key_bytes(&raw_pub);
        let pub_b64 = B64.encode(raw_pub);

        let now_u64 = unix_secs_u64();
        let face_vals: Vec<f64> = face_embedding.iter().map(|&v| v as f64).collect();
        let voice_val = match voiceprint {
            Some(vp) => Value::Array(vp.iter().map(|&v| json!(v as f64)).collect()),
            None => Value::Null,
        };
        let template_payload = json!({
            "face_embedding": face_vals,
            "voiceprint": voice_val,
            "uks_namespace": "default",
            "enrolled_at": now_u64,
        });
        let template_bytes =
            serde_json::to_vec(&template_payload).map_err(|e| format!("JSON encode error: {e}"))?;
        let biometric_sha256 = sha256_hex(&template_bytes);

        let mut t_nonce = [0u8; 12];
        let mut k_nonce = [0u8; 12];
        OsRng.fill_bytes(&mut t_nonce);
        OsRng.fill_bytes(&mut k_nonce);

        let bio_aad = format!("{did}:biometrics:v1");
        let key_aad = format!("{did}:ed25519:v1");

        let t_ct = cipher
            .encrypt(
                Nonce::from_slice(&t_nonce),
                Payload {
                    msg: &template_bytes,
                    aad: bio_aad.as_bytes(),
                },
            )
            .map_err(|_| "AES-256-GCM biometric template encryption failed".to_string())?;
        let k_ct = cipher
            .encrypt(
                Nonce::from_slice(&k_nonce),
                Payload {
                    msg: &raw_priv,
                    aad: key_aad.as_bytes(),
                },
            )
            .map_err(|_| "AES-256-GCM private key encryption failed".to_string())?;

        // Use integer UNIX seconds so canonical JSON matches Python `json.dumps` identically
        let mut manifest = json!({
            "schema_version": "impressioncore.virtual_id.v1",
            "did": did,
            "subject_name": clean_name,
            "public_key_b64": pub_b64,
            "biometric_commitment_sha256": biometric_sha256,
            "avatar_mesh_sha256": Value::Null,
            "voice_model_sha256": Value::Null,
            "uks_namespace": "default",
            "liveness_method": liveness_method,
            "key_protection": "windows_dpapi",
            "issued_at": now_u64,
            "updated_at": now_u64,
        });
        let canon = canonical_manifest_bytes(&manifest)?;
        let sig = signing_key.sign(&canon);
        if let Some(obj) = manifest.as_object_mut() {
            obj.insert(
                "signature_ed25519_b64".to_string(),
                Value::String(B64.encode(sig.to_bytes())),
            );
        }
        let manifest_str =
            serde_json::to_string(&manifest).map_err(|e| format!("Manifest JSON error: {e}"))?;

        conn.execute(
            "INSERT INTO identities (
                did, subject_name, public_key_b64,
                private_key_nonce, private_key_ciphertext,
                template_nonce, template_ciphertext,
                manifest_json, created_at, updated_at, revoked
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 0)",
            params![
                did,
                clean_name,
                pub_b64,
                t_slice(&k_nonce),
                k_ct,
                t_slice(&t_nonce),
                t_ct,
                manifest_str,
                now_u64 as f64,
                now_u64 as f64,
            ],
        )
        .map_err(|e| format!("SQLite identity insert failed: {e}"))?;

        Ok((did, manifest))
    }

    /// Verify Ed25519 manifest + decrypt AES-256-GCM templates in-memory only + match biometrics.
    #[allow(clippy::too_many_arguments)]
    pub fn verify_identity(
        &self,
        did: &str,
        face_embedding: Option<&[f32]>,
        voiceprint: Option<&[f32]>,
        face_threshold: f32,
        voice_threshold: f32,
        require_enrolled_modalities: bool,
    ) -> Result<VaultVerificationResult, String> {
        let conn = self.connect()?;
        let row: Option<(Vec<u8>, Vec<u8>, String, i64)> = conn
            .query_row(
                "SELECT template_nonce, template_ciphertext, manifest_json, revoked FROM identities WHERE did = ?1",
                params![did],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()
            .map_err(|e| format!("SQLite verify query failed: {e}"))?;

        let Some((t_nonce, t_ct, manifest_str, revoked)) = row else {
            return Ok(VaultVerificationResult {
                verified: false,
                did: did.to_string(),
                subject_name: None,
                face_similarity: None,
                voice_similarity: None,
                assurance_tier: "none".to_string(),
                reason: "unknown_did".to_string(),
            });
        };
        if revoked != 0 {
            return Ok(VaultVerificationResult {
                verified: false,
                did: did.to_string(),
                subject_name: None,
                face_similarity: None,
                voice_similarity: None,
                assurance_tier: "none".to_string(),
                reason: "identity_revoked".to_string(),
            });
        }

        let manifest: Value =
            serde_json::from_str(&manifest_str).map_err(|e| format!("Bad manifest JSON: {e}"))?;
        let subject_name = manifest
            .get("subject_name")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned);
        if let Err(reason) = verify_provenance_manifest(&manifest) {
            return Ok(VaultVerificationResult {
                verified: false,
                did: did.to_string(),
                subject_name,
                face_similarity: None,
                voice_similarity: None,
                assurance_tier: "none".to_string(),
                reason,
            });
        }

        if t_nonce.len() != 12 {
            return Err("Invalid AES-GCM template nonce length".to_string());
        }
        let master_key = self.unseal_master_key(&conn)?;
        let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&master_key));
        let bio_aad = format!("{did}:biometrics:v1");
        let plaintext = cipher
            .decrypt(
                Nonce::from_slice(&t_nonce),
                Payload {
                    msg: &t_ct,
                    aad: bio_aad.as_bytes(),
                },
            )
            .map_err(|_| "AES-256-GCM biometric template decryption failed".to_string())?;

        let stored: Value = serde_json::from_slice(&plaintext)
            .map_err(|e| format!("Decrypted biometric template JSON error: {e}"))?;

        let stored_face: Option<Vec<f32>> = stored
            .get("face_embedding")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_f64)
                    .map(|v| v as f32)
                    .collect()
            });
        let stored_voice: Option<Vec<f32>> = stored
            .get("voiceprint")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_f64)
                    .map(|v| v as f32)
                    .collect()
            });

        if require_enrolled_modalities {
            if stored_face.is_some() && face_embedding.is_none() {
                return Ok(VaultVerificationResult {
                    verified: false,
                    did: did.to_string(),
                    subject_name,
                    face_similarity: None,
                    voice_similarity: None,
                    assurance_tier: "none".to_string(),
                    reason: "missing_enrolled_face".to_string(),
                });
            }
            if stored_voice.is_some() && voiceprint.is_none() {
                return Ok(VaultVerificationResult {
                    verified: false,
                    did: did.to_string(),
                    subject_name,
                    face_similarity: None,
                    voice_similarity: None,
                    assurance_tier: "none".to_string(),
                    reason: "missing_enrolled_voiceprint".to_string(),
                });
            }
        }

        let mut face_sim = None;
        let mut face_ok = true;
        if let (Some(probe), Some(ref enrolled)) = (face_embedding, &stored_face) {
            let s = cosine_similarity(probe, enrolled);
            face_sim = Some(s);
            face_ok = s >= face_threshold;
        }

        let mut voice_sim = None;
        let mut voice_ok = true;
        if let (Some(probe), Some(ref enrolled)) = (voiceprint, &stored_voice) {
            let s = cosine_similarity(probe, enrolled);
            voice_sim = Some(s);
            voice_ok = s >= voice_threshold;
        }

        let verified = (face_embedding.is_some() || voiceprint.is_some()) && face_ok && voice_ok;
        let assurance_tier = if verified {
            if face_embedding.is_some() && voiceprint.is_some() && stored_voice.is_some() {
                "sovereign_multimodal"
            } else if face_embedding.is_some() {
                "standard_visual"
            } else {
                "standard_voice"
            }
        } else {
            "none"
        };
        let reason = if verified {
            "verified"
        } else if !face_ok {
            "face_mismatch"
        } else {
            "voice_mismatch"
        };

        Ok(VaultVerificationResult {
            verified,
            did: did.to_string(),
            subject_name,
            face_similarity: face_sim,
            voice_similarity: voice_sim,
            assurance_tier: assurance_tier.to_string(),
            reason: reason.to_string(),
        })
    }

    /// Inspect and verify the cryptographic integrity + DPAPI/AES-256-GCM decryption of a stored DID.
    pub fn audit_did_integrity(&self, did: &str) -> Result<Value, String> {
        let conn = self.connect()?;
        let row: Option<(Vec<u8>, Vec<u8>, String, i64)> = conn
            .query_row(
                "SELECT template_nonce, template_ciphertext, manifest_json, revoked FROM identities WHERE did = ?1",
                params![did],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()
            .map_err(|e| format!("SQLite audit query failed: {e}"))?;
        let Some((t_nonce, t_ct, manifest_str, revoked)) = row else {
            return Err("unknown_did".to_string());
        };
        if revoked != 0 {
            return Err("identity_revoked".to_string());
        }
        let manifest: Value =
            serde_json::from_str(&manifest_str).map_err(|e| format!("Bad manifest JSON: {e}"))?;
        verify_provenance_manifest(&manifest)?;
        let master_key = self.unseal_master_key(&conn)?;
        let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&master_key));
        let bio_aad = format!("{did}:biometrics:v1");
        let plaintext = cipher
            .decrypt(
                Nonce::from_slice(&t_nonce),
                Payload {
                    msg: &t_ct,
                    aad: bio_aad.as_bytes(),
                },
            )
            .map_err(|_| "AES-256-GCM decryption failed".to_string())?;
        let stored: Value =
            serde_json::from_slice(&plaintext).map_err(|e| format!("Bad template JSON: {e}"))?;
        let face_dim = stored
            .get("face_embedding")
            .and_then(Value::as_array)
            .map(Vec::len)
            .unwrap_or(0);
        let voice_dim = stored
            .get("voiceprint")
            .and_then(Value::as_array)
            .map(Vec::len)
            .unwrap_or(0);
        Ok(json!({
            "valid": true,
            "did": did,
            "subject_name": manifest.get("subject_name").and_then(Value::as_str).unwrap_or(""),
            "face_dim": face_dim,
            "voice_dim": voice_dim,
            "commitment_match": manifest.get("biometric_commitment_sha256").and_then(Value::as_str) == Some(sha256_hex(&plaintext).as_str()),
        }))
    }
}

fn t_slice(bytes: &[u8]) -> &[u8] {
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_dpapi_aesgcm_vault_round_trips_and_rejects_impostor() {
        let tmp_dir = std::env::temp_dir().join("impressioncore_rust_vault_test");
        let _ = fs::create_dir_all(&tmp_dir);
        let db_path = tmp_dir.join(format!("vault_{}.db", unix_secs_u64()));
        let _ = fs::remove_file(&db_path);

        let vault = SharedVirtualIdVault::open_or_create(&db_path).expect("create vault");
        let mut face_a = [0.0f32; 512];
        for (i, v) in face_a.iter_mut().enumerate() {
            *v = ((i as f32) * 0.13).sin();
        }
        crate::l2_normalize(&mut face_a);
        let mut voice_a = [0.0f32; 256];
        for (i, v) in voice_a.iter_mut().enumerate() {
            *v = ((i as f32) * 0.21).cos();
        }
        crate::l2_normalize(&mut voice_a);

        let (did, manifest) = vault
            .enroll_identity("Kirk LaSalle", &face_a, Some(&voice_a), "kinect_3d_depth_veto")
            .expect("enroll");
        assert!(did.starts_with("did:key:z"));
        verify_provenance_manifest(&manifest).expect("verify manifest");

        let ok = vault
            .verify_identity(&did, Some(&face_a), Some(&voice_a), 0.72, 0.70, true)
            .expect("verify self");
        assert!(ok.verified);
        assert_eq!(ok.assurance_tier, "sovereign_multimodal");

        let missing_voice = vault
            .verify_identity(&did, Some(&face_a), None, 0.72, 0.70, true)
            .expect("missing voice");
        assert!(!missing_voice.verified);
        assert_eq!(missing_voice.reason, "missing_enrolled_voiceprint");

        let mut impostor = face_a;
        for v in &mut impostor {
            *v = -*v;
        }
        let bad = vault
            .verify_identity(&did, Some(&impostor), Some(&voice_a), 0.72, 0.70, true)
            .expect("verify impostor");
        assert!(!bad.verified);
        assert_eq!(bad.reason, "face_mismatch");

        let audit = vault.audit_did_integrity(&did).expect("audit");
        assert_eq!(audit.get("valid").and_then(Value::as_bool), Some(true));
        assert_eq!(audit.get("face_dim").and_then(Value::as_u64), Some(512));
        assert_eq!(audit.get("voice_dim").and_then(Value::as_u64), Some(256));
        assert_eq!(
            audit.get("commitment_match").and_then(Value::as_bool),
            Some(true)
        );

        let _ = fs::remove_file(&db_path);
    }
}
