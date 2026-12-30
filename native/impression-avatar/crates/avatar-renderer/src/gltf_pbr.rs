//! Multi-primitive glTF 2.0 `.glb` / `.gltf` / `.vrm` PBR + 52-ARKit Morph Target Importer
//! adapted from OpenAvatarStudio (MIT OR Apache-2.0).

use std::fs;
use std::path::{Component, Path, PathBuf};

use impression_avatar_core::{ArkIt52Weights, ARKIT_52_NAMES};
use serde_json::Value;

use crate::types::{
    AlphaMode, MaterialKind, MorphTargetDeltas, PbrScene, PbrSubMesh, TextureAsset, Vec3,
};

pub const MAX_GLB_BYTES: usize = 128 * 1024 * 1024;
pub const MAX_ACCESSOR_COUNT: usize = 1_500_000;

#[derive(Debug, Clone)]
pub struct ImportedGltfAvatar {
    pub source_name: String,
    pub submeshes: Vec<PbrSubMesh>,
    pub recognized_morphs: Vec<String>,
    pub total_triangles: usize,
    pub total_vertices: usize,
}

impl ImportedGltfAvatar {
    pub fn build_posed_scene(
        &self,
        weights: &ArkIt52Weights,
        head_yaw_rad: f32,
        head_pitch_rad: f32,
        head_roll_rad: f32,
    ) -> PbrScene {
        let transform_pt = move |pt: Vec3| -> Vec3 {
            pt.rotate_z(head_roll_rad)
                .rotate_x(head_pitch_rad)
                .rotate_y(head_yaw_rad)
        };

        let mut submeshes = self.submeshes.clone();
        for sm in &mut submeshes {
            let mut moved = false;
            for mt in &sm.morph_targets {
                let w = weights.weights[mt.ark_index];
                if w > 1e-4 {
                    for &(idx, delta) in &mt.deltas {
                        if let Some(p) = sm.positions.get_mut(idx as usize) {
                            *p = p.add(delta.scale(w));
                            moved = true;
                        }
                    }
                }
            }
            if moved {
                sm.recompute_normals();
                sm.recompute_tangents();
            }
            for p in &mut sm.positions {
                *p = transform_pt(*p);
            }
            for n in &mut sm.normals {
                *n = transform_pt(*n).normalize();
            }
            for t in &mut sm.tangents {
                let tv = transform_pt(Vec3::new(t[0], t[1], t[2])).normalize();
                t[0] = tv.x;
                t[1] = tv.y;
                t[2] = tv.z;
            }
        }

        PbrScene {
            submeshes,
            eye_centers: [
                transform_pt(Vec3::new(-0.26, 0.16, 0.56)),
                transform_pt(Vec3::new(0.26, 0.16, 0.56)),
            ],
            eye_radius: 0.12,
        }
    }
}

pub fn discover_glb_files(repo_root: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut dirs = vec![
        repo_root.join("static").join("avatars"),
        repo_root.join("models").join("avatars"),
    ];
    if let Ok(oa_dir) = std::env::var("IMPRESSIONCORE_OPENAVATAR_DIR") {
        dirs.push(PathBuf::from(oa_dir).join("checks"));
    }
    if let Some(parent) = repo_root.parent() {
        dirs.push(parent.join("OpenAvatarStudio").join("checks"));
    }
    for dir in dirs {
        if let Ok(entries) = fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
                    if ext.eq_ignore_ascii_case("glb") || ext.eq_ignore_ascii_case("vrm") {
                        found.push(path);
                    }
                }
            }
        }
    }
    found.sort();
    found
}

fn read_u32_le(bytes: &[u8], off: usize) -> Option<u32> {
    let s = bytes.get(off..off + 4)?;
    Some(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

fn read_f32_le(bytes: &[u8], off: usize) -> Option<f32> {
    let s = bytes.get(off..off + 4)?;
    Some(f32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

fn read_u16_le(bytes: &[u8], off: usize) -> Option<u16> {
    let s = bytes.get(off..off + 2)?;
    Some(u16::from_le_bytes([s[0], s[1]]))
}

fn b64_val(b: u8) -> Option<u8> {
    match b {
        b'A'..=b'Z' => Some(b - b'A'),
        b'a'..=b'z' => Some(b - b'a' + 26),
        b'0'..=b'9' => Some(b - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

pub fn decode_base64(input: &str) -> Result<Vec<u8>, String> {
    let clean: Vec<u8> = input
        .bytes()
        .filter(|b| !b.is_ascii_whitespace())
        .collect();
    if clean.is_empty() {
        return Ok(Vec::new());
    }
    if !clean.len().is_multiple_of(4) {
        return Err("invalid base64 length".to_string());
    }
    let mut out = Vec::with_capacity((clean.len() / 4) * 3);
    for chunk in clean.chunks(4) {
        let a = b64_val(chunk[0]).ok_or("invalid base64 char")?;
        let b = b64_val(chunk[1]).ok_or("invalid base64 char")?;
        out.push((a << 2) | (b >> 4));
        if chunk[2] != b'=' {
            let c = b64_val(chunk[2]).ok_or("invalid base64 char")?;
            out.push(((b & 0x0f) << 4) | (c >> 2));
            if chunk[3] != b'=' {
                let d = b64_val(chunk[3]).ok_or("invalid base64 char")?;
                out.push(((c & 0x03) << 6) | d);
            }
        }
    }
    Ok(out)
}

fn accessor_slice<'a>(
    doc: &Value,
    bin: &'a [u8],
    acc_idx: usize,
) -> Result<(&'a [u8], usize, u32, usize, String), String> {
    let acc = doc["accessors"]
        .get(acc_idx)
        .ok_or_else(|| format!("missing accessor {acc_idx}"))?;
    let count = acc["count"].as_u64().ok_or("accessor missing count")? as usize;
    let comp_type = acc["componentType"]
        .as_u64()
        .ok_or("accessor missing componentType")? as u32;
    let acc_type = acc["type"]
        .as_str()
        .ok_or("accessor missing type")?
        .to_string();
    let acc_off = acc.get("byteOffset").and_then(Value::as_u64).unwrap_or(0) as usize;
    let bv_idx = acc["bufferView"]
        .as_u64()
        .ok_or("accessor missing bufferView")? as usize;
    let bv = doc["bufferViews"]
        .get(bv_idx)
        .ok_or_else(|| format!("missing bufferView {bv_idx}"))?;
    let bv_off = bv.get("byteOffset").and_then(Value::as_u64).unwrap_or(0) as usize;
    let bv_len = bv["byteLength"]
        .as_u64()
        .ok_or("bufferView missing byteLength")? as usize;
    let stride = bv.get("byteStride").and_then(Value::as_u64).unwrap_or(0) as usize;
    let start = bv_off
        .checked_add(acc_off)
        .ok_or("bufferView offset overflow")?;
    let end = bv_off
        .checked_add(bv_len)
        .ok_or("bufferView end overflow")?;
    if end > bin.len() || start > end {
        return Err(format!("accessor {acc_idx} out of BIN bounds"));
    }
    Ok((&bin[start..end], count, comp_type, stride, acc_type))
}

fn read_vec3_accessor(doc: &Value, bin: &[u8], acc_idx: usize) -> Result<Vec<Vec3>, String> {
    let (data, count, comp, stride, ty) = accessor_slice(doc, bin, acc_idx)?;
    if comp != 5126 || ty != "VEC3" {
        return Err(format!("expected VEC3 f32 accessor {acc_idx}"));
    }
    if count > MAX_ACCESSOR_COUNT {
        return Err("VEC3 accessor count exceeds limit".to_string());
    }
    let step = if stride == 0 { 12 } else { stride };
    if step < 12 {
        return Err("VEC3 stride too small".to_string());
    }
    let needed = if count == 0 {
        0
    } else {
        (count - 1)
            .checked_mul(step)
            .and_then(|o| o.checked_add(12))
            .ok_or("VEC3 size overflow")?
    };
    if needed > data.len() {
        return Err("VEC3 exceeds buffer bounds".to_string());
    }
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let o = i * step;
        let x = read_f32_le(data, o).ok_or("truncated VEC3 x")?;
        let y = read_f32_le(data, o + 4).ok_or("truncated VEC3 y")?;
        let z = read_f32_le(data, o + 8).ok_or("truncated VEC3 z")?;
        if !x.is_finite() || !y.is_finite() || !z.is_finite() {
            return Err("non-finite float in VEC3".to_string());
        }
        out.push(Vec3::new(x, y, z));
    }
    Ok(out)
}

fn read_vec2_accessor(doc: &Value, bin: &[u8], acc_idx: usize) -> Result<Vec<[f32; 2]>, String> {
    let (data, count, comp, stride, ty) = accessor_slice(doc, bin, acc_idx)?;
    if comp != 5126 || ty != "VEC2" || count > MAX_ACCESSOR_COUNT {
        return Err(format!("invalid VEC2 accessor {acc_idx}"));
    }
    let step = if stride == 0 { 8 } else { stride };
    if step < 8 {
        return Err("VEC2 stride too small".to_string());
    }
    let needed = if count == 0 {
        0
    } else {
        (count - 1)
            .checked_mul(step)
            .and_then(|o| o.checked_add(8))
            .ok_or("VEC2 size overflow")?
    };
    if needed > data.len() {
        return Err("VEC2 exceeds buffer bounds".to_string());
    }
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let o = i * step;
        let x = read_f32_le(data, o).unwrap_or(0.0);
        let y = read_f32_le(data, o + 4).unwrap_or(0.0);
        out.push([
            if x.is_finite() { x } else { 0.0 },
            if y.is_finite() { y } else { 0.0 },
        ]);
    }
    Ok(out)
}

fn read_vec4_accessor(doc: &Value, bin: &[u8], acc_idx: usize) -> Result<Vec<[f32; 4]>, String> {
    let (data, count, comp, stride, ty) = accessor_slice(doc, bin, acc_idx)?;
    if comp != 5126 || ty != "VEC4" || count > MAX_ACCESSOR_COUNT {
        return Err(format!("invalid VEC4 accessor {acc_idx}"));
    }
    let step = if stride == 0 { 16 } else { stride };
    if step < 16 {
        return Err("VEC4 stride too small".to_string());
    }
    let needed = if count == 0 {
        0
    } else {
        (count - 1)
            .checked_mul(step)
            .and_then(|o| o.checked_add(16))
            .ok_or("VEC4 size overflow")?
    };
    if needed > data.len() {
        return Err("VEC4 exceeds buffer bounds".to_string());
    }
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let o = i * step;
        let x = read_f32_le(data, o).ok_or("truncated VEC4")?;
        let y = read_f32_le(data, o + 4).ok_or("truncated VEC4")?;
        let z = read_f32_le(data, o + 8).ok_or("truncated VEC4")?;
        let w = read_f32_le(data, o + 12).ok_or("truncated VEC4")?;
        out.push([x, y, z, w]);
    }
    Ok(out)
}

fn read_indices_accessor(
    doc: &Value,
    bin: &[u8],
    acc_idx: usize,
    v_count: usize,
) -> Result<Vec<[u32; 3]>, String> {
    let (data, count, comp, _stride, ty) = accessor_slice(doc, bin, acc_idx)?;
    if ty != "SCALAR" || !count.is_multiple_of(3) || count > MAX_ACCESSOR_COUNT * 3 {
        return Err(format!("invalid index accessor {acc_idx}"));
    }
    let elem_size = match comp {
        5121 => 1usize,
        5123 => 2usize,
        5125 => 4usize,
        _ => return Err(format!("unsupported index componentType {comp}")),
    };
    if count.checked_mul(elem_size).ok_or("index overflow")? > data.len() {
        return Err("index accessor exceeds buffer bounds".to_string());
    }
    let mut flat = Vec::with_capacity(count);
    for i in 0..count {
        let idx = match comp {
            5121 => data[i] as u32,
            5123 => read_u16_le(data, i * 2).ok_or("truncated u16")? as u32,
            5125 => read_u32_le(data, i * 4).ok_or("truncated u32")?,
            _ => unreachable!(),
        };
        if idx as usize >= v_count {
            return Err(format!(
                "triangle index {idx} out of bounds for vertex count {v_count}"
            ));
        }
        flat.push(idx);
    }
    Ok(flat.as_chunks::<3>().0.to_vec())
}

fn decode_gltf_image(doc: &Value, bin: &[u8], tex_idx: usize, srgb: bool) -> Option<TextureAsset> {
    let tex = doc.get("textures")?.get(tex_idx)?;
    let img_idx = tex.get("source")?.as_u64()? as usize;
    let img_val = doc.get("images")?.get(img_idx)?;
    let raw_bytes: Vec<u8> =
        if let Some(bv_idx) = img_val.get("bufferView").and_then(Value::as_u64) {
            let bv = doc.get("bufferViews")?.get(bv_idx as usize)?;
            let off = bv.get("byteOffset").and_then(Value::as_u64).unwrap_or(0) as usize;
            let len = bv.get("byteLength")?.as_u64()? as usize;
            bin.get(off..off.checked_add(len)?)?.to_vec()
        } else {
            let uri = img_val.get("uri").and_then(Value::as_str)?;
            let (_, b64) = uri.split_once(";base64,")?;
            decode_base64(b64).ok()?
        };
    TextureAsset::decode_from_memory(&raw_bytes, 2048, srgb)
}

pub fn resolve_safe_external_buffer(base_dir: &Path, uri: &str) -> Result<Vec<u8>, String> {
    if uri.is_empty()
        || uri.contains(':')
        || uri.contains('\\')
        || uri.starts_with('/')
        || uri.contains('\0')
    {
        return Err(format!("disallowed external glTF buffer URI '{uri}'"));
    }
    for comp in Path::new(uri).components() {
        if !matches!(comp, Component::Normal(_)) {
            return Err(format!("disallowed path component in '{uri}'"));
        }
    }
    let canon_base = base_dir
        .canonicalize()
        .map_err(|e| format!("cannot canonicalize base dir: {e}"))?;
    let canon_file = canon_base
        .join(uri)
        .canonicalize()
        .map_err(|e| format!("failed resolving sibling buffer '{uri}': {e}"))?;
    if !canon_file.starts_with(&canon_base) {
        return Err(format!("external glTF buffer escapes base dir: '{uri}'"));
    }
    let meta = fs::metadata(&canon_file).map_err(|e| e.to_string())?;
    if !meta.is_file() || meta.len() > MAX_GLB_BYTES as u64 {
        return Err("invalid sibling glTF buffer size".to_string());
    }
    fs::read(&canon_file).map_err(|e| e.to_string())
}

fn guess_material_kind(name: &str, alpha_mode: AlphaMode, has_tex: bool) -> MaterialKind {
    let l = name.to_ascii_lowercase();
    if l.contains("cornea") {
        MaterialKind::EyeCornea
    } else if l.contains("eye") || l.contains("iris") || l.contains("sclera") {
        MaterialKind::EyeInner
    } else if l.contains("teeth") || l.contains("tooth") {
        MaterialKind::Teeth
    } else if l.contains("tongue") || l.contains("gum") {
        MaterialKind::GumsTongue
    } else if l.contains("hair")
        || l.contains("brow")
        || l.contains("lash")
        || l.contains("beard")
        || alpha_mode == AlphaMode::AlphaCutout
    {
        if has_tex {
            MaterialKind::TexturedHair
        } else {
            MaterialKind::HairCard
        }
    } else if l.contains("shirt") || l.contains("cloth") || l.contains("outfit") {
        MaterialKind::Cloth
    } else if l.contains("head") || l.contains("skin") || l.contains("face") || l.contains("body") {
        MaterialKind::Skin
    } else {
        MaterialKind::StandardPbr
    }
}

pub fn load_gltf_avatar_from_path(path: &Path) -> Result<ImportedGltfAvatar, String> {
    let meta =
        fs::metadata(path).map_err(|e| format!("cannot stat '{}': {e}", path.display()))?;
    if meta.len() > MAX_GLB_BYTES as u64 {
        return Err(format!("glTF exceeds {MAX_GLB_BYTES} bytes"));
    }
    let bytes = fs::read(path).map_err(|e| format!("cannot read '{}': {e}", path.display()))?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "avatar.glb".to_string());
    load_gltf_avatar_from_bytes(&bytes, &name, path.parent())
}

pub fn load_gltf_avatar_from_bytes(
    bytes: &[u8],
    source_name: &str,
    base_dir: Option<&Path>,
) -> Result<ImportedGltfAvatar, String> {
    if bytes.len() > MAX_GLB_BYTES {
        return Err(format!("glTF payload exceeds {MAX_GLB_BYTES} bytes"));
    }
    let (doc, bin): (Value, Vec<u8>) = if bytes.len() >= 12 && &bytes[0..4] == b"glTF" {
        let ver = read_u32_le(bytes, 4).ok_or("invalid GLB header")?;
        if ver != 2 {
            return Err(format!("unsupported GLB version {ver}"));
        }
        let total = read_u32_le(bytes, 8).ok_or("invalid GLB length")? as usize;
        if total > bytes.len() {
            return Err("truncated GLB payload".to_string());
        }
        let mut off = 12usize;
        let mut json_opt: Option<Value> = None;
        let mut bin_buf = Vec::new();
        while off + 8 <= total {
            let chunk_len = read_u32_le(bytes, off).ok_or("truncated chunk len")? as usize;
            let chunk_type = read_u32_le(bytes, off + 4).ok_or("truncated chunk type")?;
            let start = off + 8;
            let end = start.checked_add(chunk_len).ok_or("chunk overflow")?;
            if end > total {
                return Err("truncated GLB chunk".to_string());
            }
            match chunk_type {
                0x4E4F_534A => {
                    json_opt = Some(
                        serde_json::from_slice(&bytes[start..end])
                            .map_err(|e| format!("invalid GLB JSON: {e}"))?,
                    );
                }
                0x004E_4942 => {
                    bin_buf = bytes[start..end].to_vec();
                }
                _ => {}
            }
            off = end;
        }
        (json_opt.ok_or("GLB missing JSON chunk")?, bin_buf)
    } else {
        let doc: Value =
            serde_json::from_slice(bytes).map_err(|e| format!("invalid glTF JSON: {e}"))?;
        let mut bin_buf = Vec::new();
        if let Some(uri) = doc["buffers"]
            .get(0)
            .and_then(|b| b.get("uri"))
            .and_then(Value::as_str)
        {
            if let Some((_, b64)) = uri.split_once(";base64,") {
                bin_buf = decode_base64(b64)?;
            } else if let Some(dir) = base_dir {
                bin_buf = resolve_safe_external_buffer(dir, uri)?;
            } else {
                return Err("external glTF buffer disallowed without base dir".to_string());
            }
        }
        (doc, bin_buf)
    };

    let meshes = doc["meshes"]
        .as_array()
        .ok_or("glTF document has no meshes")?;
    let mut submeshes = Vec::new();
    let mut recognized_morphs = Vec::new();
    let mut min_b = [f32::INFINITY; 3];
    let mut max_b = [f32::NEG_INFINITY; 3];

    for mesh_val in meshes {
        let mesh_target_names: Vec<String> = mesh_val
            .get("extras")
            .and_then(|e| e.get("targetNames"))
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(ToOwned::to_owned))
                    .collect()
            })
            .unwrap_or_default();

        let Some(prims) = mesh_val["primitives"].as_array() else {
            continue;
        };
        for (p_idx, prim) in prims.iter().enumerate() {
            let attrs = &prim["attributes"];
            let Some(pos_acc) = attrs.get("POSITION").and_then(Value::as_u64) else {
                continue;
            };
            let positions = read_vec3_accessor(&doc, &bin, pos_acc as usize)?;
            let v_count = positions.len();
            if v_count == 0 {
                continue;
            }
            for p in &positions {
                min_b[0] = min_b[0].min(p.x);
                min_b[1] = min_b[1].min(p.y);
                min_b[2] = min_b[2].min(p.z);
                max_b[0] = max_b[0].max(p.x);
                max_b[1] = max_b[1].max(p.y);
                max_b[2] = max_b[2].max(p.z);
            }

            let indices = if let Some(idx_acc) = prim.get("indices").and_then(Value::as_u64) {
                read_indices_accessor(&doc, &bin, idx_acc as usize, v_count)?
            } else {
                (0..(v_count / 3) * 3)
                    .step_by(3)
                    .map(|i| [i as u32, (i + 1) as u32, (i + 2) as u32])
                    .collect()
            };

            let uvs = attrs
                .get("TEXCOORD_0")
                .and_then(Value::as_u64)
                .and_then(|a| read_vec2_accessor(&doc, &bin, a as usize).ok())
                .filter(|u| u.len() == v_count)
                .unwrap_or_else(|| vec![[0.5, 0.5]; v_count]);

            let mut mat_name = format!("Primitive_{p_idx}");
            let mut base_rgb = [228u8, 192, 168];
            let mut roughness = 0.45f32;
            let mut metallic = 0.0f32;
            let mut alpha_mode = AlphaMode::Opaque;
            let mut double_sided = false;
            let mut custom_albedo = None;
            let mut custom_normal = None;

            if let Some(m_idx) = prim.get("material").and_then(Value::as_u64) {
                if let Some(mat) = doc.get("materials").and_then(|a| a.get(m_idx as usize)) {
                    if let Some(n) = mat.get("name").and_then(Value::as_str) {
                        mat_name = n.to_string();
                    }
                    double_sided = mat
                        .get("doubleSided")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    if let Some(am) = mat.get("alphaMode").and_then(Value::as_str) {
                        alpha_mode = match am {
                            "MASK" => AlphaMode::AlphaCutout,
                            "BLEND" => AlphaMode::AlphaBlend,
                            _ => AlphaMode::Opaque,
                        };
                    }
                    if let Some(pbr) = mat.get("pbrMetallicRoughness") {
                        if let Some(bcf) = pbr.get("baseColorFactor").and_then(Value::as_array) {
                            if bcf.len() >= 3 {
                                base_rgb = [
                                    (bcf[0].as_f64().unwrap_or(1.0) * 255.0).clamp(0.0, 255.0)
                                        as u8,
                                    (bcf[1].as_f64().unwrap_or(1.0) * 255.0).clamp(0.0, 255.0)
                                        as u8,
                                    (bcf[2].as_f64().unwrap_or(1.0) * 255.0).clamp(0.0, 255.0)
                                        as u8,
                                ];
                            }
                        }
                        roughness = pbr
                            .get("roughnessFactor")
                            .and_then(Value::as_f64)
                            .unwrap_or(0.45) as f32;
                        metallic = pbr
                            .get("metallicFactor")
                            .and_then(Value::as_f64)
                            .unwrap_or(0.0) as f32;
                        if let Some(tex_idx) = pbr
                            .get("baseColorTexture")
                            .and_then(|t| t.get("index"))
                            .and_then(Value::as_u64)
                        {
                            custom_albedo = decode_gltf_image(&doc, &bin, tex_idx as usize, true);
                        }
                    }
                    if let Some(ntex_idx) = mat
                        .get("normalTexture")
                        .and_then(|t| t.get("index"))
                        .and_then(Value::as_u64)
                    {
                        custom_normal = decode_gltf_image(&doc, &bin, ntex_idx as usize, false);
                    }
                }
            }

            let kind = guess_material_kind(&mat_name, alpha_mode, custom_albedo.is_some());
            let colors = if let Some(c_acc) = attrs.get("COLOR_0").and_then(Value::as_u64) {
                if let Ok(v3) = read_vec3_accessor(&doc, &bin, c_acc as usize) {
                    v3.into_iter().map(|c| [c.x, c.y, c.z, 1.0]).collect()
                } else {
                    read_vec4_accessor(&doc, &bin, c_acc as usize)
                        .unwrap_or_else(|_| vec![[1.0, 1.0, 1.0, 1.0]; v_count])
                }
            } else if kind == MaterialKind::Skin {
                vec![[0.0, 1.0, 0.35, 1.0]; v_count]
            } else {
                vec![[1.0, 1.0, 1.0, 1.0]; v_count]
            };

            let mut sm = PbrSubMesh::new(
                &mat_name,
                kind,
                base_rgb,
                roughness,
                metallic,
                alpha_mode,
                double_sided,
            );
            sm.is_scanned_asset = custom_albedo.is_some();
            sm.positions = positions;
            sm.uvs = uvs;
            sm.colors = colors;
            sm.indices = indices;
            sm.custom_albedo = custom_albedo;
            sm.custom_normal = custom_normal;

            let mut loaded_normals = false;
            if let Some(n_acc) = attrs.get("NORMAL").and_then(Value::as_u64) {
                if let Ok(nrms) = read_vec3_accessor(&doc, &bin, n_acc as usize) {
                    if nrms.len() == v_count {
                        sm.normals = nrms.into_iter().map(Vec3::normalize).collect();
                        loaded_normals = true;
                    }
                }
            }
            if !loaded_normals {
                sm.recompute_normals();
            }
            let mut loaded_tangents = false;
            if let Some(t_acc) = attrs.get("TANGENT").and_then(Value::as_u64) {
                if let Ok(tans) = read_vec4_accessor(&doc, &bin, t_acc as usize) {
                    if tans.len() == v_count {
                        sm.tangents = tans;
                        loaded_tangents = true;
                    }
                }
            }
            if !loaded_tangents {
                sm.recompute_tangents();
            }

            let prim_target_names: Vec<String> = prim
                .get("extras")
                .and_then(|e| e.get("targetNames"))
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str().map(ToOwned::to_owned))
                        .collect()
                })
                .unwrap_or_else(|| mesh_target_names.clone());

            if let Some(targets_arr) = prim.get("targets").and_then(Value::as_array) {
                for (t_idx, target_val) in targets_arr.iter().enumerate() {
                    let Some(t_name) = prim_target_names.get(t_idx) else {
                        continue;
                    };
                    let Some(ark_idx) = ArkIt52Weights::index_of_fuzzy(t_name) else {
                        continue;
                    };
                    let Some(dp_acc) = target_val.get("POSITION").and_then(Value::as_u64) else {
                        continue;
                    };
                    let Ok(d_positions) = read_vec3_accessor(&doc, &bin, dp_acc as usize) else {
                        continue;
                    };
                    let mut deltas = Vec::new();
                    for (vi, dp) in d_positions.iter().enumerate() {
                        if vi < v_count && dp.len() > 1e-5 {
                            deltas.push((vi as u32, *dp));
                        }
                    }
                    if !deltas.is_empty() {
                        let label = ARKIT_52_NAMES[ark_idx].to_string();
                        if !recognized_morphs.contains(&label) {
                            recognized_morphs.push(label);
                        }
                        sm.morph_targets.push(MorphTargetDeltas {
                            ark_index: ark_idx,
                            deltas,
                        });
                    }
                }
            }
            submeshes.push(sm);
        }
    }

    if submeshes.is_empty() {
        return Err("glTF file contained no valid triangle primitives".to_string());
    }

    let height = (max_b[1] - min_b[1]).max(1e-4);
    let center = Vec3::new(
        (min_b[0] + max_b[0]) * 0.5,
        (min_b[1] + max_b[1]) * 0.5 + height * 0.12,
        (min_b[2] + max_b[2]) * 0.5,
    );
    let scale = 2.45 / height;
    for sm in &mut submeshes {
        for p in &mut sm.positions {
            *p = p.sub(center).scale(scale);
        }
        for mt in &mut sm.morph_targets {
            for (_, dp) in &mut mt.deltas {
                *dp = dp.scale(scale);
            }
        }
    }

    let total_triangles = submeshes.iter().map(|s| s.indices.len()).sum();
    let total_vertices = submeshes.iter().map(|s| s.positions.len()).sum();

    Ok(ImportedGltfAvatar {
        source_name: source_name.to_string(),
        submeshes,
        recognized_morphs,
        total_triangles,
        total_vertices,
    })
}
