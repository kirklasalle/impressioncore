//! Pre-fitted 163-Bone CC0 MakeHuman Skeletal Human + 60 FACS Facial Muscle Pose Solver
//! adapted from OpenAvatarStudio (MIT OR Apache-2.0) with sub-millisecond per-frame LBS posing.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use impression_avatar_core::{ArkIt52Weights, GazeKinematicsStep};
use serde_json::Value;

use crate::types::{
    AlphaMode, Cc0CharacterConfig, Cc0EyeColor, Cc0HairStyle, Cc0SkinStyle, GpuSkinnedSubMesh,
    GpuSkinningFrame, Mat4, MaterialKind, PbrScene, PbrSubMesh, SkinnedPbrVertex, TextureAsset,
    Vec3, MAX_SKIN_BONES,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoneGroup {
    SpineTorso,
    CervicalHead,
    CraniofacialMuscle,
    Limbs,
}

#[derive(Debug, Clone, Copy)]
pub struct SkinInfluence {
    pub joints: [u16; 4],
    pub weights: [f32; 4],
}

impl Default for SkinInfluence {
    fn default() -> Self {
        Self {
            joints: [0, 0, 0, 0],
            weights: [1.0, 0.0, 0.0, 0.0],
        }
    }
}

#[derive(Debug, Clone)]
pub struct BoneDef {
    pub name: String,
    pub parent: Option<usize>,
    pub group: BoneGroup,
    pub rest_head: Vec3,
    pub rest_tail: Vec3,
}

#[derive(Debug, Clone)]
pub struct HumanSkeleton {
    pub bones: Vec<BoneDef>,
    pub bone_index: HashMap<String, usize>,
    pub vertex_influences: Vec<SkinInfluence>,
}

#[derive(Debug, Clone)]
pub struct FacsPoseUnit {
    pub bone_deltas: Vec<(usize, [f32; 9])>,
}

#[derive(Debug, Clone)]
pub struct FacsPoseLibrary {
    pub units: HashMap<String, FacsPoseUnit>,
}

#[derive(Debug, Clone)]
struct ParsedObj {
    verts: Vec<Vec3>,
    uvs: Vec<[f32; 2]>,
    faces: Vec<(String, [usize; 3], [Option<usize>; 3])>,
}

#[derive(Debug, Clone)]
struct MhcloBinding {
    verts: [usize; 3],
    weights: [f32; 3],
    offset: Vec3,
}

#[derive(Debug, Clone)]
struct PreFittedMesh {
    name: String,
    rest_positions: Vec<Vec3>,
    influences: Vec<SkinInfluence>,
    uvs: Vec<[f32; 2]>,
    colors: Vec<[f32; 4]>,
    indices: Vec<[u32; 3]>,
    tri_min_rest_y: Vec<f32>,
    material: MaterialKind,
    alpha_mode: AlphaMode,
    roughness: f32,
    metallic: f32,
    double_sided: bool,
    albedo: Option<TextureAsset>,
    normal: Option<TextureAsset>,
    seat_head_fwd_offset: f32,
}

pub struct Cc0HumanRig {
    pub source_dir: PathBuf,
    pub skeleton: HumanSkeleton,
    pub facs: FacsPoseLibrary,
    head_rest_center: Vec3,
    eye_mid_rest: Vec3,
    body: PreFittedMesh,
    skin_male: Option<TextureAsset>,
    skin_female: Option<TextureAsset>,
    eyes_inner: Option<PreFittedMesh>,
    eyes_cornea: Option<PreFittedMesh>,
    eye_blue: Option<TextureAsset>,
    eye_green: Option<TextureAsset>,
    eye_brown: Option<TextureAsset>,
    teeth: Option<PreFittedMesh>,
    tongue: Option<PreFittedMesh>,
    eyebrow: Option<PreFittedMesh>,
    eyelashes: Option<PreFittedMesh>,
    hair_short: Option<PreFittedMesh>,
    hair_bob: Option<PreFittedMesh>,
    hair_afro: Option<PreFittedMesh>,
    shirt: Option<PreFittedMesh>,
    shirt_is_colored: bool,
}

pub fn discover_cc0_human_dir(repo_root: &Path) -> Option<PathBuf> {
    let mut candidates = vec![repo_root.join("static").join("cc0_human")];
    if let Ok(oa_dir) = std::env::var("IMPRESSIONCORE_OPENAVATAR_DIR") {
        let base = PathBuf::from(oa_dir);
        candidates.push(base.join("app").join("assets").join("cc0_human"));
        candidates.push(base.join("cc0_human"));
    }
    if let Some(parent) = repo_root.parent() {
        candidates.push(
            parent
                .join("OpenAvatarStudio")
                .join("app")
                .join("assets")
                .join("cc0_human"),
        );
    }
    candidates
        .into_iter()
        .find(|d| d.join("base.obj").is_file() && d.join("default.mhskel").is_file())
}

fn mat3_mul(a: [f32; 9], b: [f32; 9]) -> [f32; 9] {
    let mut r = [0.0f32; 9];
    for row in 0..3 {
        for col in 0..3 {
            r[row * 3 + col] =
                a[row * 3] * b[col] + a[row * 3 + 1] * b[3 + col] + a[row * 3 + 2] * b[6 + col];
        }
    }
    r
}

fn mat3_transpose(a: [f32; 9]) -> [f32; 9] {
    [a[0], a[3], a[6], a[1], a[4], a[7], a[2], a[5], a[8]]
}

fn mat3_rot_x(rad: f32) -> [f32; 9] {
    let (s, c) = rad.sin_cos();
    [1.0, 0.0, 0.0, 0.0, c, -s, 0.0, s, c]
}

fn mat3_rot_y(rad: f32) -> [f32; 9] {
    let (s, c) = rad.sin_cos();
    [c, 0.0, s, 0.0, 1.0, 0.0, -s, 0.0, c]
}

fn mat3_rot_z(rad: f32) -> [f32; 9] {
    let (s, c) = rad.sin_cos();
    [c, -s, 0.0, s, c, 0.0, 0.0, 0.0, 1.0]
}

fn mat3_euler_xyz(rx: f32, ry: f32, rz: f32) -> [f32; 9] {
    mat3_mul(mat3_rot_y(ry), mat3_mul(mat3_rot_x(rx), mat3_rot_z(rz)))
}

fn mat3_to_quat(m: [f32; 9]) -> [f32; 4] {
    let tr = m[0] + m[4] + m[8];
    if tr > 0.0 {
        let s = (tr + 1.0).sqrt() * 2.0;
        [
            (m[7] - m[5]) / s,
            (m[2] - m[6]) / s,
            (m[3] - m[1]) / s,
            0.25 * s,
        ]
    } else if m[0] > m[4] && m[0] > m[8] {
        let s = (1.0 + m[0] - m[4] - m[8]).sqrt() * 2.0;
        [
            0.25 * s,
            (m[1] + m[3]) / s,
            (m[2] + m[6]) / s,
            (m[7] - m[5]) / s,
        ]
    } else if m[4] > m[8] {
        let s = (1.0 + m[4] - m[0] - m[8]).sqrt() * 2.0;
        [
            (m[1] + m[3]) / s,
            0.25 * s,
            (m[5] + m[7]) / s,
            (m[2] - m[6]) / s,
        ]
    } else {
        let s = (1.0 + m[8] - m[0] - m[4]).sqrt() * 2.0;
        [
            (m[2] + m[6]) / s,
            (m[5] + m[7]) / s,
            0.25 * s,
            (m[3] - m[1]) / s,
        ]
    }
}

fn quat_to_mat3(q: [f32; 4]) -> [f32; 9] {
    let l = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3])
        .sqrt()
        .max(1e-6);
    let (x, y, z, w) = (q[0] / l, q[1] / l, q[2] / l, q[3] / l);
    [
        1.0 - 2.0 * (y * y + z * z),
        2.0 * (x * y - z * w),
        2.0 * (x * z + y * w),
        2.0 * (x * y + z * w),
        1.0 - 2.0 * (x * x + z * z),
        2.0 * (y * z - x * w),
        2.0 * (x * z - y * w),
        2.0 * (y * z + x * w),
        1.0 - 2.0 * (x * x + y * y),
    ]
}

fn bvh_zup_to_obj_yup(r_bvh: [f32; 9]) -> [f32; 9] {
    let c = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, -1.0, 0.0];
    mat3_mul(c, mat3_mul(r_bvh, mat3_transpose(c)))
}

fn classify_bone_group(name: &str) -> BoneGroup {
    let l = name.to_ascii_lowercase();
    if l.contains("neck") || l == "head" {
        BoneGroup::CervicalHead
    } else if l.contains("spine")
        || l.contains("clavicle")
        || l.contains("pelvis")
        || l == "root"
        || l.contains("breast")
    {
        BoneGroup::SpineTorso
    } else if l.contains("upperarm")
        || l.contains("lowerarm")
        || l.contains("wrist")
        || l.contains("finger")
        || l.contains("shoulder")
        || l.contains("leg")
        || l.contains("foot")
        || l.contains("toe")
        || l.contains("metacarpal")
    {
        BoneGroup::Limbs
    } else {
        BoneGroup::CraniofacialMuscle
    }
}

fn centroid_of_indices(verts: &[Vec3], indices: &[usize]) -> Vec3 {
    let mut sum = Vec3::ZERO;
    let mut cnt = 0usize;
    for &idx in indices {
        if let Some(&v) = verts.get(idx) {
            sum = sum.add(v);
            cnt += 1;
        }
    }
    if cnt > 0 {
        sum.scale(1.0 / cnt as f32)
    } else {
        Vec3::ZERO
    }
}

impl HumanSkeleton {
    fn load(dir: &Path, base_verts: &[Vec3]) -> Result<Self, String> {
        let skel_str = fs::read_to_string(dir.join("default.mhskel"))
            .map_err(|e| format!("failed reading default.mhskel: {e}"))?;
        let weights_str = fs::read_to_string(dir.join("default_weights.mhw"))
            .map_err(|e| format!("failed reading default_weights.mhw: {e}"))?;

        let skel_val: Value =
            serde_json::from_str(&skel_str).map_err(|e| format!("invalid .mhskel: {e}"))?;
        let bones_obj = skel_val["bones"]
            .as_object()
            .ok_or(".mhskel missing bones")?;
        let joints_obj = skel_val["joints"]
            .as_object()
            .ok_or(".mhskel missing joints")?;

        let parse_joint_verts = |jname: &str| -> Vec<usize> {
            joints_obj
                .get(jname)
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_u64().map(|u| u as usize))
                        .collect()
                })
                .unwrap_or_default()
        };

        let mut parent_map: HashMap<String, Option<String>> = HashMap::new();
        let mut head_map: HashMap<String, Vec<usize>> = HashMap::new();
        let mut tail_map: HashMap<String, Vec<usize>> = HashMap::new();
        for (name, bval) in bones_obj {
            parent_map.insert(
                name.clone(),
                bval.get("parent")
                    .and_then(Value::as_str)
                    .map(ToOwned::to_owned),
            );
            head_map.insert(
                name.clone(),
                parse_joint_verts(bval.get("head").and_then(Value::as_str).unwrap_or("")),
            );
            tail_map.insert(
                name.clone(),
                parse_joint_verts(bval.get("tail").and_then(Value::as_str).unwrap_or("")),
            );
        }

        let mut raw_names: Vec<String> = parent_map.keys().cloned().collect();
        raw_names.sort();
        let mut ordered = Vec::with_capacity(raw_names.len());
        let mut visited: HashMap<String, bool> = HashMap::new();
        fn visit(
            name: &str,
            pmap: &HashMap<String, Option<String>>,
            vis: &mut HashMap<String, bool>,
            ord: &mut Vec<String>,
        ) -> Result<(), String> {
            match vis.get(name) {
                Some(true) => return Ok(()),
                Some(false) => return Err(format!("cyclic bone '{name}'")),
                None => {}
            }
            vis.insert(name.to_string(), false);
            if let Some(Some(p)) = pmap.get(name) {
                if pmap.contains_key(p) {
                    visit(p, pmap, vis, ord)?;
                }
            }
            vis.insert(name.to_string(), true);
            ord.push(name.to_string());
            Ok(())
        }
        for n in &raw_names {
            visit(n, &parent_map, &mut visited, &mut ordered)?;
        }

        let mut bone_index = HashMap::with_capacity(ordered.len());
        for (i, n) in ordered.iter().enumerate() {
            bone_index.insert(n.clone(), i);
        }

        let mut bones = Vec::with_capacity(ordered.len());
        for name in &ordered {
            let parent = parent_map
                .get(name)
                .and_then(|o| o.as_ref())
                .and_then(|pn| bone_index.get(pn).copied());
            let hv = head_map.remove(name).unwrap_or_default();
            let tv = tail_map.remove(name).unwrap_or_default();
            bones.push(BoneDef {
                name: name.clone(),
                parent,
                group: classify_bone_group(name),
                rest_head: centroid_of_indices(base_verts, &hv),
                rest_tail: centroid_of_indices(base_verts, &tv),
            });
        }

        let w_val: Value =
            serde_json::from_str(&weights_str).map_err(|e| format!("invalid .mhw: {e}"))?;
        let w_obj = w_val["weights"].as_object().ok_or(".mhw missing weights")?;
        let mut per_vert: Vec<Vec<(u16, f32)>> = vec![Vec::new(); base_verts.len()];
        for (bname, arr_val) in w_obj {
            let Some(&b_idx) = bone_index.get(bname) else {
                continue;
            };
            let Some(arr) = arr_val.as_array() else {
                continue;
            };
            for pair in arr {
                if let Some(p) = pair.as_array() {
                    if p.len() >= 2 {
                        if let (Some(vi), Some(wt)) = (p[0].as_u64(), p[1].as_f64()) {
                            let viu = vi as usize;
                            let wf = wt as f32;
                            if viu < per_vert.len() && wf > 1e-4 && wf.is_finite() {
                                per_vert[viu].push((b_idx as u16, wf));
                            }
                        }
                    }
                }
            }
        }

        let default_bone = bone_index
            .get("head")
            .or_else(|| bone_index.get("spine01"))
            .copied()
            .unwrap_or(0) as u16;
        let mut vertex_influences = Vec::with_capacity(base_verts.len());
        for mut infs in per_vert {
            if infs.is_empty() {
                vertex_influences.push(SkinInfluence {
                    joints: [default_bone, 0, 0, 0],
                    weights: [1.0, 0.0, 0.0, 0.0],
                });
                continue;
            }
            infs.sort_by(|a, b| b.1.total_cmp(&a.1));
            infs.truncate(4);
            let sum: f32 = infs.iter().map(|x| x.1).sum();
            let mut joints = [0u16; 4];
            let mut weights = [0.0f32; 4];
            if sum > 1e-6 {
                for (k, &(j, w)) in infs.iter().enumerate() {
                    joints[k] = j;
                    weights[k] = w / sum;
                }
            } else {
                joints[0] = default_bone;
                weights[0] = 1.0;
            }
            vertex_influences.push(SkinInfluence { joints, weights });
        }

        Ok(Self {
            bones,
            bone_index,
            vertex_influences,
        })
    }

    #[inline]
    pub fn bone_idx(&self, name: &str) -> Option<usize> {
        self.bone_index.get(name).copied()
    }
}

impl FacsPoseLibrary {
    fn load(dir: &Path, skel: &HumanSkeleton) -> Result<Self, String> {
        let json_str = fs::read_to_string(dir.join("face-poseunits.json"))
            .map_err(|e| format!("failed reading face-poseunits.json: {e}"))?;
        let bvh_str = fs::read_to_string(dir.join("face-poseunits.bvh"))
            .map_err(|e| format!("failed reading face-poseunits.bvh: {e}"))?;
        let meta: Value = serde_json::from_str(&json_str).map_err(|e| e.to_string())?;
        let frame_names: Vec<String> = meta["framemapping"]
            .as_array()
            .ok_or("missing framemapping")?
            .iter()
            .filter_map(|v| v.as_str().map(ToOwned::to_owned))
            .collect();

        struct ChanGroup {
            bone_name: String,
            start_col: usize,
            channels: Vec<String>,
        }
        let mut groups = Vec::new();
        let mut stack: Vec<String> = Vec::new();
        let mut col = 0usize;
        let mut lines = bvh_str.lines();
        for line in lines.by_ref() {
            let t = line.trim();
            if t == "MOTION" {
                break;
            }
            if let Some(rest) = t.strip_prefix("ROOT ").or_else(|| t.strip_prefix("JOINT ")) {
                stack.push(rest.trim().to_string());
            } else if t == "End Site" {
                stack.push("__END__".to_string());
            } else if t == "}" {
                let _ = stack.pop();
            } else if let Some(rest) = t.strip_prefix("CHANNELS ") {
                let mut parts = rest.split_whitespace();
                let count: usize = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
                let chans: Vec<String> = parts.map(ToOwned::to_owned).collect();
                if let Some(bn) = stack.last() {
                    if bn != "__END__" {
                        groups.push(ChanGroup {
                            bone_name: bn.clone(),
                            start_col: col,
                            channels: chans,
                        });
                    }
                }
                col += count;
            }
        }

        let mut frames: Vec<Vec<f32>> = Vec::new();
        for line in lines {
            let t = line.trim();
            if t.is_empty() || t.starts_with("Frames:") || t.starts_with("Frame Time:") {
                continue;
            }
            let vals: Vec<f32> = t
                .split_whitespace()
                .filter_map(|s| s.parse::<f32>().ok())
                .collect();
            if vals.len() >= col {
                frames.push(vals);
            }
        }
        if frames.is_empty() {
            return Err("face-poseunits.bvh has no frames".to_string());
        }

        let eval_rot = |frame: &[f32], g: &ChanGroup| -> [f32; 9] {
            let mut r = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];
            for (ci, cname) in g.channels.iter().enumerate() {
                let rad = frame.get(g.start_col + ci).copied().unwrap_or(0.0).to_radians();
                let step = match cname.as_str() {
                    "Xrotation" => mat3_rot_x(rad),
                    "Yrotation" => mat3_rot_y(rad),
                    "Zrotation" => mat3_rot_z(rad),
                    _ => continue,
                };
                r = mat3_mul(r, step);
            }
            r
        };

        let rest = &frames[0];
        let mut units = HashMap::new();
        for (fi, name) in frame_names.iter().enumerate() {
            if fi == 0 || fi >= frames.len() {
                continue;
            }
            let frame = &frames[fi];
            let mut bone_deltas = Vec::new();
            for g in &groups {
                let Some(b_idx) = skel.bone_idx(&g.bone_name) else {
                    continue;
                };
                if skel.bones[b_idx].group != BoneGroup::CraniofacialMuscle {
                    continue;
                }
                let r_delta = mat3_mul(eval_rot(frame, g), mat3_transpose(eval_rot(rest, g)));
                if r_delta[0] + r_delta[4] + r_delta[8] > 2.999_85 {
                    continue;
                }
                bone_deltas.push((b_idx, bvh_zup_to_obj_yup(r_delta)));
            }
            units.insert(name.clone(), FacsPoseUnit { bone_deltas });
        }
        Ok(Self { units })
    }
}

fn parse_obj_str(text: &str) -> ParsedObj {
    let mut verts = Vec::with_capacity(20_000);
    let mut uvs = Vec::with_capacity(20_000);
    let mut faces = Vec::with_capacity(25_000);
    let mut cur_group = String::from("body");

    for line in text.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        if let Some(rest) = t.strip_prefix("g ") {
            cur_group = rest.trim().to_string();
        } else if let Some(rest) = t.strip_prefix("v ") {
            let mut it = rest.split_whitespace();
            if let (Some(xs), Some(ys), Some(zs)) = (it.next(), it.next(), it.next()) {
                if let (Ok(x), Ok(y), Ok(z)) =
                    (xs.parse::<f32>(), ys.parse::<f32>(), zs.parse::<f32>())
                {
                    verts.push(Vec3::new(x, y, z));
                }
            }
        } else if let Some(rest) = t.strip_prefix("vt ") {
            let mut it = rest.split_whitespace();
            if let (Some(us), Some(vs)) = (it.next(), it.next()) {
                if let (Ok(u), Ok(v)) = (us.parse::<f32>(), vs.parse::<f32>()) {
                    uvs.push([u, 1.0 - v]);
                }
            }
        } else if let Some(rest) = t.strip_prefix("f ") {
            let toks: Vec<&str> = rest.split_whitespace().collect();
            if toks.len() < 3 {
                continue;
            }
            let parse_corner = |tok: &str| -> Option<(usize, Option<usize>)> {
                let mut parts = tok.split('/');
                let vi_raw = parts.next()?.parse::<isize>().ok()?;
                let vi = if vi_raw > 0 {
                    (vi_raw - 1) as usize
                } else {
                    verts.len().checked_add_signed(vi_raw)?
                };
                let vt = parts.next().and_then(|s| {
                    if s.is_empty() {
                        None
                    } else {
                        let r = s.parse::<isize>().ok()?;
                        if r > 0 {
                            Some((r - 1) as usize)
                        } else {
                            uvs.len().checked_add_signed(r)
                        }
                    }
                });
                Some((vi, vt))
            };
            let corners: Vec<(usize, Option<usize>)> =
                toks.iter().filter_map(|&tk| parse_corner(tk)).collect();
            for k in 1..(corners.len().saturating_sub(1)) {
                let (c0, c1, c2) = (corners[0], corners[k], corners[k + 1]);
                faces.push((cur_group.clone(), [c0.0, c1.0, c2.0], [c0.1, c1.1, c2.1]));
            }
        }
    }
    ParsedObj { verts, uvs, faces }
}

type MhcloParsed = (
    Vec<MhcloBinding>,
    Vec<usize>,
    (usize, usize, f32),
    (usize, usize, f32),
    (usize, usize, f32),
);

fn parse_mhclo(text: &str) -> MhcloParsed {
    let mut bindings = Vec::new();
    let mut delete_verts = Vec::new();
    let mut in_verts = false;
    let mut in_delete_verts = false;
    let mut xs = (0usize, 0usize, 1.0f32);
    let mut ys = (0usize, 0usize, 1.0f32);
    let mut zs = (0usize, 0usize, 1.0f32);

    for line in text.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        let words: Vec<&str> = t.split_whitespace().collect();
        if in_delete_verts {
            let mut i = 0;
            let mut ended = false;
            while i < words.len() {
                if i + 2 < words.len() && words[i + 1] == "-" {
                    if let (Ok(a), Ok(b)) =
                        (words[i].parse::<usize>(), words[i + 2].parse::<usize>())
                    {
                        let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
                        for v in lo..=hi {
                            delete_verts.push(v);
                        }
                        i += 3;
                        continue;
                    }
                }
                if let Ok(v) = words[i].parse::<usize>() {
                    delete_verts.push(v);
                    i += 1;
                    continue;
                }
                if words[i].chars().next().is_some_and(|c| c.is_ascii_alphabetic()) {
                    in_delete_verts = false;
                    ended = true;
                    break;
                }
                i += 1;
            }
            if !ended {
                continue;
            }
        }
        if in_verts {
            if words[0] == "delete_verts" {
                in_verts = false;
                in_delete_verts = true;
                continue;
            }
            if matches!(words[0], "material" | "z_depth" | "name" | "obj_file") {
                continue;
            }
            if words.len() == 1 {
                if let Ok(v) = words[0].parse::<usize>() {
                    bindings.push(MhcloBinding {
                        verts: [v, v, v],
                        weights: [1.0, 0.0, 0.0],
                        offset: Vec3::ZERO,
                    });
                    continue;
                }
            }
            if words.len() >= 9 {
                if let (Ok(v0), Ok(v1), Ok(v2), Ok(w0), Ok(w1), Ok(w2), Ok(d0), Ok(d1), Ok(d2)) = (
                    words[0].parse::<usize>(),
                    words[1].parse::<usize>(),
                    words[2].parse::<usize>(),
                    words[3].parse::<f32>(),
                    words[4].parse::<f32>(),
                    words[5].parse::<f32>(),
                    words[6].parse::<f32>(),
                    words[7].parse::<f32>(),
                    words[8].parse::<f32>(),
                ) {
                    bindings.push(MhcloBinding {
                        verts: [v0, v1, v2],
                        weights: [w0, w1, w2],
                        offset: Vec3::new(d0, d1, d2),
                    });
                    continue;
                }
            }
            if words[0].chars().next().is_some_and(|c| c.is_ascii_alphabetic()) {
                in_verts = false;
            }
        }
        match words[0] {
            "verts" => {
                in_verts = true;
                in_delete_verts = false;
            }
            "delete_verts" => {
                in_verts = false;
                in_delete_verts = true;
            }
            "x_scale" if words.len() >= 4 => {
                if let (Ok(a), Ok(b), Ok(c)) =
                    (words[1].parse(), words[2].parse(), words[3].parse())
                {
                    xs = (a, b, c);
                }
            }
            "y_scale" if words.len() >= 4 => {
                if let (Ok(a), Ok(b), Ok(c)) =
                    (words[1].parse(), words[2].parse(), words[3].parse())
                {
                    ys = (a, b, c);
                }
            }
            "z_scale" if words.len() >= 4 => {
                if let (Ok(a), Ok(b), Ok(c)) =
                    (words[1].parse(), words[2].parse(), words[3].parse())
                {
                    zs = (a, b, c);
                }
            }
            _ => {}
        }
    }
    (bindings, delete_verts, xs, ys, zs)
}

fn compute_scale_ratio(verts: &[Vec3], spec: (usize, usize, f32), axis: usize) -> f32 {
    if spec.2.abs() < 1e-5 {
        return 1.0;
    }
    let (Some(a), Some(b)) = (verts.get(spec.0), verts.get(spec.1)) else {
        return 1.0;
    };
    let d = match axis {
        0 => (b.x - a.x).abs(),
        1 => (b.y - a.y).abs(),
        _ => (b.z - a.z).abs(),
    };
    if d < 1e-4 {
        1.0
    } else {
        (d / spec.2).clamp(0.4, 2.5)
    }
}

fn fit_barycentric_vertices(
    bindings: &[MhcloBinding],
    obj_vert_count: usize,
    xs: (usize, usize, f32),
    ys: (usize, usize, f32),
    zs: (usize, usize, f32),
    base_verts: &[Vec3],
    base_infs: &[SkinInfluence],
) -> (Vec<Vec3>, Vec<SkinInfluence>) {
    let sx = compute_scale_ratio(base_verts, xs, 0);
    let sy = compute_scale_ratio(base_verts, ys, 1);
    let sz = compute_scale_ratio(base_verts, zs, 2);
    let mut pos_out = Vec::with_capacity(obj_vert_count);
    let mut inf_out = Vec::with_capacity(obj_vert_count);

    for b in bindings.iter().take(obj_vert_count) {
        let p0 = base_verts.get(b.verts[0]).copied().unwrap_or(Vec3::ZERO);
        let p1 = base_verts.get(b.verts[1]).copied().unwrap_or(p0);
        let p2 = base_verts.get(b.verts[2]).copied().unwrap_or(p0);
        let p = p0
            .scale(b.weights[0])
            .add(p1.scale(b.weights[1]))
            .add(p2.scale(b.weights[2]))
            .add(Vec3::new(b.offset.x * sx, b.offset.y * sy, b.offset.z * sz));
        pos_out.push(p);

        let mut accum: [(u16, f32); 12] = [(0, 0.0); 12];
        let mut len = 0usize;
        for m in 0..3 {
            let bw = b.weights[m].max(0.0);
            if bw <= 1e-5 {
                continue;
            }
            let inf = base_infs.get(b.verts[m]).copied().unwrap_or_default();
            for k in 0..4 {
                let iw = inf.weights[k] * bw;
                if iw <= 1e-5 {
                    continue;
                }
                let j = inf.joints[k];
                if let Some(slot) = accum[..len].iter_mut().find(|(ej, _)| *ej == j) {
                    slot.1 += iw;
                } else if len < 12 {
                    accum[len] = (j, iw);
                    len += 1;
                }
            }
        }
        if len == 0 {
            inf_out.push(base_infs.get(b.verts[0]).copied().unwrap_or_default());
        } else {
            accum[..len].sort_by(|a, b| b.1.total_cmp(&a.1));
            let take = len.min(4);
            let sum: f32 = accum[..take].iter().map(|x| x.1).sum();
            let mut joints = [0u16; 4];
            let mut weights = [0.0f32; 4];
            if sum > 1e-6 {
                for k in 0..take {
                    joints[k] = accum[k].0;
                    weights[k] = accum[k].1 / sum;
                }
            } else {
                weights[0] = 1.0;
            }
            inf_out.push(SkinInfluence { joints, weights });
        }
    }
    (pos_out, inf_out)
}

#[allow(clippy::too_many_arguments)]
fn load_prefitted_accessory(
    dir: &Path,
    name: &str,
    obj_file: &str,
    mhclo_file: &str,
    albedo_file: &str,
    normal_file: Option<&str>,
    material: MaterialKind,
    alpha_mode: AlphaMode,
    roughness: f32,
    metallic: f32,
    double_sided: bool,
    seat_head_fwd_offset: f32,
    base_verts: &[Vec3],
    base_infs: &[SkinInfluence],
) -> Option<(PreFittedMesh, Vec<usize>)> {
    let obj_text = fs::read_to_string(dir.join(obj_file)).ok()?;
    let mhclo_text = fs::read_to_string(dir.join(mhclo_file)).ok()?;
    let obj = parse_obj_str(&obj_text);
    let (bindings, delete_verts, xs, ys, zs) = parse_mhclo(&mhclo_text);
    if bindings.len() < obj.verts.len() {
        return None;
    }
    let (fitted_pos, fitted_infs) = fit_barycentric_vertices(
        &bindings,
        obj.verts.len(),
        xs,
        ys,
        zs,
        base_verts,
        base_infs,
    );

    let mut rest_positions = Vec::with_capacity(fitted_pos.len());
    let mut influences = Vec::with_capacity(fitted_pos.len());
    let mut uvs = Vec::with_capacity(fitted_pos.len());
    let mut colors = Vec::with_capacity(fitted_pos.len());
    let mut indices = Vec::with_capacity(obj.faces.len());
    let mut tri_min_rest_y = Vec::with_capacity(obj.faces.len());
    let mut remap: HashMap<(usize, Option<usize>), u32> = HashMap::with_capacity(fitted_pos.len());

    for (_grp, tri_v, tri_vt) in &obj.faces {
        if tri_v.iter().any(|&vi| vi >= fitted_pos.len()) {
            continue;
        }
        let min_y = fitted_pos[tri_v[0]]
            .y
            .min(fitted_pos[tri_v[1]].y)
            .min(fitted_pos[tri_v[2]].y);
        let mut out_tri = [0u32; 3];
        for k in 0..3 {
            let key = (tri_v[k], tri_vt[k]);
            let ni = *remap.entry(key).or_insert_with(|| {
                let idx = rest_positions.len() as u32;
                rest_positions.push(fitted_pos[tri_v[k]]);
                influences.push(fitted_infs[tri_v[k]]);
                uvs.push(
                    tri_vt[k]
                        .and_then(|u| obj.uvs.get(u).copied())
                        .unwrap_or([0.5, 0.5]),
                );
                colors.push([1.0, 1.0, 1.0, 1.0]);
                idx
            });
            out_tri[k] = ni;
        }
        indices.push(out_tri);
        tri_min_rest_y.push(min_y);
    }

    let albedo = TextureAsset::load_from_path(&dir.join(albedo_file), 1024, true);
    let normal = normal_file.and_then(|nf| TextureAsset::load_from_path(&dir.join(nf), 1024, false));

    Some((
        PreFittedMesh {
            name: name.to_string(),
            rest_positions,
            influences,
            uvs,
            colors,
            indices,
            tri_min_rest_y,
            material,
            alpha_mode,
            roughness,
            metallic,
            double_sided,
            albedo,
            normal,
            seat_head_fwd_offset,
        },
        delete_verts,
    ))
}

fn load_prefitted_two_layer_eyes(
    dir: &Path,
    base_verts: &[Vec3],
    base_infs: &[SkinInfluence],
    eye_l_rest: Vec3,
    eye_r_rest: Vec3,
) -> Option<(PreFittedMesh, PreFittedMesh, Option<TextureAsset>)> {
    let obj_text = fs::read_to_string(dir.join("eyes_high_poly.obj")).ok()?;
    let mhclo_text = fs::read_to_string(dir.join("eyes_high_poly.mhclo")).ok()?;
    let obj = parse_obj_str(&obj_text);
    let (bindings, _del, xs, ys, zs) = parse_mhclo(&mhclo_text);
    if bindings.len() < obj.verts.len() {
        return None;
    }
    let (fitted_pos, fitted_infs) = fit_barycentric_vertices(
        &bindings,
        obj.verts.len(),
        xs,
        ys,
        zs,
        base_verts,
        base_infs,
    );
    let brown = TextureAsset::load_from_path(&dir.join("eye_brown.png"), 1024, true);

    let mut inner = PreFittedMesh {
        name: "CC0_EyesInner".to_string(),
        rest_positions: Vec::new(),
        influences: Vec::new(),
        uvs: Vec::new(),
        colors: Vec::new(),
        indices: Vec::new(),
        tri_min_rest_y: Vec::new(),
        material: MaterialKind::EyeInner,
        alpha_mode: AlphaMode::Opaque,
        roughness: 0.08,
        metallic: 0.0,
        double_sided: false,
        albedo: brown.clone(),
        normal: None,
        seat_head_fwd_offset: -0.0045,
    };
    let mut cornea = PreFittedMesh {
        name: "CC0_EyesCornea".to_string(),
        rest_positions: Vec::new(),
        influences: Vec::new(),
        uvs: Vec::new(),
        colors: Vec::new(),
        indices: Vec::new(),
        tri_min_rest_y: Vec::new(),
        material: MaterialKind::EyeCornea,
        alpha_mode: AlphaMode::AlphaBlend,
        roughness: 0.02,
        metallic: 0.0,
        double_sided: false,
        albedo: None,
        normal: None,
        seat_head_fwd_offset: -0.0045,
    };

    let mut inner_remap: HashMap<(usize, Option<usize>), u32> = HashMap::new();
    let mut cornea_remap: HashMap<(usize, Option<usize>), u32> = HashMap::new();

    for (_grp, tri_v, tri_vt) in &obj.faces {
        if tri_v.iter().any(|&vi| vi >= fitted_pos.len()) {
            continue;
        }
        let mut u_sum = 0.0f32;
        let mut v_sum = 0.0f32;
        for tvt in tri_vt {
            let uv = tvt
                .and_then(|u| obj.uvs.get(u).copied())
                .unwrap_or([0.5, 0.5]);
            u_sum += uv[0];
            v_sum += uv[1];
        }
        let is_cornea = (u_sum / 3.0) > 0.82 && (v_sum / 3.0) > 0.82;
        let (dst, rmap) = if is_cornea {
            (&mut cornea, &mut cornea_remap)
        } else {
            (&mut inner, &mut inner_remap)
        };
        let min_y = fitted_pos[tri_v[0]]
            .y
            .min(fitted_pos[tri_v[1]].y)
            .min(fitted_pos[tri_v[2]].y);
        let mut out_tri = [0u32; 3];
        for k in 0..3 {
            let key = (tri_v[k], tri_vt[k]);
            let ni = *rmap.entry(key).or_insert_with(|| {
                let idx = dst.rest_positions.len() as u32;
                let rp = fitted_pos[tri_v[k]];
                dst.rest_positions.push(rp);
                dst.influences.push(fitted_infs[tri_v[k]]);
                let uv = tri_vt[k]
                    .and_then(|u| obj.uvs.get(u).copied())
                    .unwrap_or([0.5, 0.5]);
                dst.uvs.push(uv);
                let side_ctr = if (rp.x - eye_l_rest.x).abs() < (rp.x - eye_r_rest.x).abs() {
                    eye_l_rest
                } else {
                    eye_r_rest
                };
                let local_y = ((rp.y - side_ctr.y) / 0.15).clamp(-1.0, 1.0);
                let (cx_uv, cy_uv) = if uv[0] > uv[1] {
                    (0.71, 0.29)
                } else {
                    (0.29, 0.71)
                };
                let du = uv[0] - cx_uv;
                let dv = uv[1] - cy_uv;
                let iris_m = if (du * du + dv * dv).sqrt() < 0.14 {
                    1.0
                } else {
                    0.0
                };
                dst.colors.push([iris_m, 0.0, local_y, 1.0]);
                idx
            });
            out_tri[k] = ni;
        }
        dst.indices.push(out_tri);
        dst.tri_min_rest_y.push(min_y);
    }

    Some((inner, cornea, brown))
}

impl Cc0HumanRig {
    pub fn load_from_dir(dir: &Path) -> Result<Self, String> {
        let base_str = fs::read_to_string(dir.join("base.obj"))
            .map_err(|e| format!("failed reading base.obj: {e}"))?;
        let base_obj = parse_obj_str(&base_str);
        if base_obj.verts.len() < 10_000 {
            return Err("base.obj appears truncated".to_string());
        }

        let skeleton = HumanSkeleton::load(dir, &base_obj.verts)?;
        let facs = FacsPoseLibrary::load(dir, &skeleton)?;

        let head_rest_center = skeleton
            .bone_idx("head")
            .map(|bi| skeleton.bones[bi].rest_head)
            .unwrap_or(Vec3::new(0.0, 6.95, 0.0));
        let el_rest = skeleton
            .bone_idx("eye.L")
            .map(|bi| skeleton.bones[bi].rest_head)
            .unwrap_or(Vec3::new(0.32, head_rest_center.y + 0.25, head_rest_center.z + 0.72));
        let er_rest = skeleton
            .bone_idx("eye.R")
            .map(|bi| skeleton.bones[bi].rest_head)
            .unwrap_or(Vec3::new(-0.32, head_rest_center.y + 0.25, head_rest_center.z + 0.72));
        let eye_mid_rest = el_rest.add(er_rest).scale(0.5);

        let skin_male = TextureAsset::load_from_path(&dir.join("skin_albedo_male.png"), 2048, true);
        let skin_female =
            TextureAsset::load_from_path(&dir.join("skin_albedo_female.png"), 2048, true);
        let eye_blue = TextureAsset::load_from_path(&dir.join("eye_blue.png"), 1024, true);
        let eye_green = TextureAsset::load_from_path(&dir.join("eye_green.png"), 1024, true);

        let eye_layers = load_prefitted_two_layer_eyes(
            dir,
            &base_obj.verts,
            &skeleton.vertex_influences,
            el_rest,
            er_rest,
        );
        let (eyes_inner, eyes_cornea, eye_brown) = match eye_layers {
            Some((i, c, b)) => (Some(i), Some(c), b),
            None => (None, None, None),
        };

        let teeth = load_prefitted_accessory(
            dir,
            "CC0_Teeth",
            "teeth_base.obj",
            "teeth_base.mhclo",
            "teeth_albedo.png",
            None,
            MaterialKind::Teeth,
            AlphaMode::Opaque,
            0.16,
            0.0,
            false,
            -0.015,
            &base_obj.verts,
            &skeleton.vertex_influences,
        )
        .map(|x| x.0);

        let tongue = load_prefitted_accessory(
            dir,
            "CC0_Tongue",
            "tongue.obj",
            "tongue.mhclo",
            "tongue_albedo.png",
            None,
            MaterialKind::GumsTongue,
            AlphaMode::Opaque,
            0.24,
            0.0,
            false,
            -0.015,
            &base_obj.verts,
            &skeleton.vertex_influences,
        )
        .map(|x| x.0);

        let eyebrow = load_prefitted_accessory(
            dir,
            "CC0_Eyebrows",
            "eyebrow.obj",
            "eyebrow.mhclo",
            "eyebrow_albedo.png",
            None,
            MaterialKind::TexturedHair,
            AlphaMode::AlphaCutout,
            0.42,
            0.0,
            true,
            0.0,
            &base_obj.verts,
            &skeleton.vertex_influences,
        )
        .map(|x| x.0);

        let eyelashes = load_prefitted_accessory(
            dir,
            "CC0_Eyelashes",
            "eyelashes.obj",
            "eyelashes.mhclo",
            "eyelashes_albedo.png",
            None,
            MaterialKind::TexturedHair,
            AlphaMode::AlphaCutout,
            0.35,
            0.0,
            true,
            0.0,
            &base_obj.verts,
            &skeleton.vertex_influences,
        )
        .map(|x| x.0);

        let hair_short = load_prefitted_accessory(
            dir,
            "CC0_Hair_Short",
            "hair_short.obj",
            "hair_short.mhclo",
            "hair_short_albedo.png",
            Some("hair_short_normal.png"),
            MaterialKind::TexturedHair,
            AlphaMode::AlphaCutout,
            0.36,
            0.0,
            true,
            0.0,
            &base_obj.verts,
            &skeleton.vertex_influences,
        )
        .map(|x| x.0);

        let hair_bob = load_prefitted_accessory(
            dir,
            "CC0_Hair_Bob",
            "hair_1.obj",
            "hair_1.mhclo",
            "hair_1_albedo.png",
            None,
            MaterialKind::TexturedHair,
            AlphaMode::AlphaCutout,
            0.34,
            0.0,
            true,
            0.0,
            &base_obj.verts,
            &skeleton.vertex_influences,
        )
        .map(|x| x.0);

        let hair_afro = load_prefitted_accessory(
            dir,
            "CC0_Hair_Afro",
            "hair_0.obj",
            "hair_0.mhclo",
            "hair_0_albedo.png",
            None,
            MaterialKind::TexturedHair,
            AlphaMode::AlphaCutout,
            0.42,
            0.0,
            true,
            0.0,
            &base_obj.verts,
            &skeleton.vertex_influences,
        )
        .map(|x| x.0);

        let shirt_loaded = load_prefitted_accessory(
            dir,
            "CC0_Shirt",
            "shirt.obj",
            "shirt.mhclo",
            "shirt_albedo.png",
            Some("shirt_normal.png"),
            MaterialKind::Cloth,
            AlphaMode::Opaque,
            0.82,
            0.0,
            false,
            0.0,
            &base_obj.verts,
            &skeleton.vertex_influences,
        );

        let mut deleted_body = vec![false; base_obj.verts.len()];
        let mut shirt_is_colored = false;
        let shirt = shirt_loaded.map(|(mesh, del)| {
            for dv in del {
                if dv < deleted_body.len() {
                    deleted_body[dv] = true;
                }
            }
            if let Some(ref tex) = mesh.albedo {
                let mut diff_sum = 0u64;
                let mut samples = 0u64;
                for chunk in tex.pixels.as_chunks::<4>().0.iter().step_by(257) {
                    let dr = (chunk[0] as i32 - chunk[1] as i32).unsigned_abs();
                    let db = (chunk[1] as i32 - chunk[2] as i32).unsigned_abs();
                    diff_sum += (dr + db) as u64;
                    samples += 1;
                }
                shirt_is_colored = samples > 0 && (diff_sum / samples) > 6;
            }
            mesh
        });

        // Pre-remap `g body` triangles + compute anatomical lip/AO/SSS translucency masks once
        let sstep = |e0: f32, e1: f32, x: f32| -> f32 {
            let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
            t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
        };
        let rest_eye_y = eye_mid_rest.y;
        let rest_eye_z = eye_mid_rest.z;

        let mut body_pos = Vec::with_capacity(18_000);
        let mut body_infs = Vec::with_capacity(18_000);
        let mut body_uvs = Vec::with_capacity(18_000);
        let mut body_cols = Vec::with_capacity(18_000);
        let mut body_idxs = Vec::with_capacity(28_000);
        let mut body_min_y = Vec::with_capacity(28_000);
        let mut body_remap: HashMap<(usize, Option<usize>), u32> = HashMap::with_capacity(18_000);

        for (grp, tri_v, tri_vt) in &base_obj.faces {
            if grp != "body" {
                continue;
            }
            let del_cnt = tri_v.iter().filter(|&&vi| deleted_body[vi]).count();
            if del_cnt >= 2 || (del_cnt >= 1 && base_obj.verts[tri_v[0]].y < rest_eye_y - 1.72) {
                continue;
            }
            let min_y = base_obj.verts[tri_v[0]]
                .y
                .min(base_obj.verts[tri_v[1]].y)
                .min(base_obj.verts[tri_v[2]].y);
            let mut out_tri = [0u32; 3];
            for k in 0..3 {
                let key = (tri_v[k], tri_vt[k]);
                let ni = *body_remap.entry(key).or_insert_with(|| {
                    let idx = body_pos.len() as u32;
                    let rp = base_obj.verts[tri_v[k]];
                    body_pos.push(rp);
                    body_infs.push(skeleton.vertex_influences[tri_v[k]]);
                    body_uvs.push(
                        tri_vt[k]
                            .and_then(|u| base_obj.uvs.get(u).copied())
                            .unwrap_or([0.5, 0.5]),
                    );

                    let dx = rp.x.abs();
                    let dy_eye = rp.y - rest_eye_y;
                    let dz_eye = rp.z - rest_eye_z;
                    let ear_t = ((dx - 0.70) / 0.22).clamp(0.0, 1.0)
                        * (1.0 - ((dy_eye + 0.15).abs() / 0.55).clamp(0.0, 1.0));
                    let nose_t = (1.0 - (dx / 0.24).clamp(0.0, 1.0))
                        * (1.0 - ((dy_eye + 0.42).abs() / 0.25).clamp(0.0, 1.0))
                        * ((dz_eye - 0.05) / 0.40).clamp(0.0, 1.0);
                    let mx = (dx / 0.235).clamp(0.0, 1.0);
                    let arch = 0.018 * (1.0 - mx * mx);
                    let my = ((dy_eye + 0.755 + arch).abs()
                        / (0.095 * (1.0 - 0.55 * mx * mx).max(0.25)))
                    .clamp(0.0, 1.0);
                    let lip_mask = (1.0 - sstep(0.45, 1.0, mx))
                        * (1.0 - sstep(0.35, 1.0, my))
                        * sstep(0.05, 0.26, dz_eye);
                    let slit_ao = 1.0
                        - 0.28
                            * (1.0 - sstep(0.0, 0.28, (dy_eye + 0.755).abs() / 0.09))
                            * (1.0 - sstep(0.55, 1.0, mx))
                            * sstep(0.05, 0.25, dz_eye);
                    let trans =
                        (0.35 + ear_t * 0.60 + nose_t * 0.45 + lip_mask * 0.25).clamp(0.0, 1.0);
                    body_cols.push([lip_mask * 0.65, slit_ao, trans, 1.0]);
                    idx
                });
                out_tri[k] = ni;
            }
            body_idxs.push(out_tri);
            body_min_y.push(min_y);
        }

        let body = PreFittedMesh {
            name: "CC0_HumanBody".to_string(),
            rest_positions: body_pos,
            influences: body_infs,
            uvs: body_uvs,
            colors: body_cols,
            indices: body_idxs,
            tri_min_rest_y: body_min_y,
            material: MaterialKind::Skin,
            alpha_mode: AlphaMode::Opaque,
            roughness: 0.42,
            metallic: 0.0,
            double_sided: false,
            albedo: skin_male.clone().or_else(|| skin_female.clone()),
            normal: None,
            seat_head_fwd_offset: 0.0,
        };

        Ok(Self {
            source_dir: dir.to_path_buf(),
            skeleton,
            facs,
            head_rest_center,
            eye_mid_rest,
            body,
            skin_male,
            skin_female,
            eyes_inner,
            eyes_cornea,
            eye_blue,
            eye_green,
            eye_brown,
            teeth,
            tongue,
            eyebrow,
            eyelashes,
            hair_short,
            hair_bob,
            hair_afro,
            shirt,
            shirt_is_colored,
        })
    }

    fn studio_focus_and_scale(&self, cfg: &Cc0CharacterConfig) -> (Vec3, f32) {
        if cfg.full_body {
            (Vec3::new(0.0, 0.05, 0.20), 0.145f32)
        } else {
            (
                Vec3::new(
                    0.0,
                    self.head_rest_center.y - 0.15,
                    self.head_rest_center.z + 0.15,
                ),
                0.72f32,
            )
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn solve_rig_pose(
        &self,
        cfg: &Cc0CharacterConfig,
        bs: &ArkIt52Weights,
        gaze: &GazeKinematicsStep,
        head_yaw_deg: f32,
        head_pitch_deg: f32,
        head_roll_deg: f32,
        time_secs: f32,
        speech_energy: f32,
    ) -> (Vec<Mat4>, [Vec3; 2], Vec3, f32, f32, f32) {
        let skel = &self.skeleton;
        let n = skel.bones.len();
        let mut local_rot_delta: Vec<[f32; 4]> = vec![[0.0, 0.0, 0.0, 1.0]; n];
        let mut local_trans_delta: Vec<Vec3> = vec![Vec3::ZERO; n];

        let blend_rot = |dst: &mut [f32; 4], m: [f32; 9], w: f32| {
            if w <= 1e-4 {
                return;
            }
            let q = mat3_to_quat(m);
            let sign = if dst[0] * q[0] + dst[1] * q[1] + dst[2] * q[2] + dst[3] * q[3] < 0.0 {
                -1.0
            } else {
                1.0
            };
            let t = w.clamp(0.0, 1.0);
            let q_blended = [
                q[0] * sign * t,
                q[1] * sign * t,
                q[2] * sign * t,
                1.0 + (q[3] * sign - 1.0) * t,
            ];
            let l = (q_blended[0] * q_blended[0]
                + q_blended[1] * q_blended[1]
                + q_blended[2] * q_blended[2]
                + q_blended[3] * q_blended[3])
            .sqrt()
            .max(1e-6);
            let (ax, ay, az, aw) = (
                q_blended[0] / l,
                q_blended[1] / l,
                q_blended[2] / l,
                q_blended[3] / l,
            );
            let (bx, by, bz, bw) = (dst[0], dst[1], dst[2], dst[3]);
            *dst = [
                aw * bx + ax * bw + ay * bz - az * by,
                aw * by - ax * bz + ay * bw + az * bx,
                aw * bz + ax * by - ay * bx + az * bw,
                aw * bw - ax * bx - ay * by - az * bz,
            ];
        };

        let mut apply_unit = |unit_name: &str, w: f32| {
            let ww = w.clamp(0.0, 1.0);
            if ww <= 0.005 {
                return;
            }
            if let Some(unit) = self.facs.units.get(unit_name) {
                for &(b_idx, r_mat) in &unit.bone_deltas {
                    blend_rot(&mut local_rot_delta[b_idx], r_mat, ww);
                }
            }
        };

        let blink_l = bs.get("eyeBlinkLeft").max(gaze.blink_weight);
        let blink_r = bs.get("eyeBlinkRight").max(gaze.blink_weight);
        let jaw_open = bs.get("jawOpen");
        let smile_l = bs.get("mouthSmileLeft");
        let smile_r = bs.get("mouthSmileRight");
        let pucker = bs.get("mouthPucker");
        let funnel = bs.get("mouthFunnel");

        apply_unit("JawDrop", jaw_open * 0.92);
        apply_unit("LeftUpperLidClosed", blink_l);
        apply_unit("RightUpperLidClosed", blink_r);
        apply_unit("LeftUpperLidOpen", bs.get("eyeWideLeft") * 0.75);
        apply_unit("RightUpperLidOpen", bs.get("eyeWideRight") * 0.75);
        apply_unit("LeftLowerLidUp", bs.get("eyeSquintLeft") * 0.75);
        apply_unit("RightLowerLidUp", bs.get("eyeSquintRight") * 0.75);

        apply_unit("LeftInnerBrowUp", bs.get("browInnerUp"));
        apply_unit("RightInnerBrowUp", bs.get("browInnerUp"));
        apply_unit("LeftOuterBrowUp", bs.get("browOuterUpLeft"));
        apply_unit("RightOuterBrowUp", bs.get("browOuterUpRight"));
        apply_unit("LeftBrowDown", bs.get("browDownLeft"));
        apply_unit("RightBrowDown", bs.get("browDownRight"));

        apply_unit("MouthLeftPullUp", smile_l);
        apply_unit("MouthRightPullUp", smile_r);
        apply_unit("LeftCheekUp", bs.get("cheekSquintLeft"));
        apply_unit("RightCheekUp", bs.get("cheekSquintRight"));
        apply_unit("NasolabialDeepener", (smile_l + smile_r) * 0.45);

        apply_unit("MouthLeftPullDown", bs.get("mouthFrownLeft"));
        apply_unit("MouthRightPullDown", bs.get("mouthFrownRight"));
        apply_unit("MouthLeftPullSide", bs.get("mouthStretchLeft") * 0.85);
        apply_unit("MouthRightPullSide", bs.get("mouthStretchRight") * 0.85);

        apply_unit("LipsKiss", pucker.max(funnel * 0.75));
        apply_unit("UpperLipForward", (pucker + funnel) * 0.55);
        apply_unit("lowerLipForward", (pucker + funnel) * 0.55);
        apply_unit(
            "lowerLipUp",
            (bs.get("mouthPressLeft") + bs.get("mouthPressRight")) * 0.48,
        );
        apply_unit(
            "UpperLipUp",
            (bs.get("mouthUpperUpLeft") + bs.get("mouthUpperUpRight")) * 0.48,
        );
        apply_unit(
            "lowerLipDown",
            (bs.get("mouthLowerDownLeft") + bs.get("mouthLowerDownRight")) * 0.48,
        );
        apply_unit(
            "NoseWrinkler",
            (bs.get("noseSneerLeft") + bs.get("noseSneerRight")) * 0.5,
        );
        apply_unit("CheeksPump", bs.get("cheekPuff"));
        apply_unit("TongueOut", bs.get("tongueOut"));

        // Biological TrueGaze VOR + saccades around anatomical eye.L / eye.R pivots
        let eye_yaw_rad = gaze.eye_yaw_deg.to_radians().clamp(-0.34, 0.34);
        let eye_pitch_rad = (-gaze.eye_pitch_deg).to_radians().clamp(-0.24, 0.24);
        for ename in ["eye.L", "eye.R"] {
            if let Some(ei) = skel.bone_idx(ename) {
                blend_rot(
                    &mut local_rot_delta[ei],
                    mat3_euler_xyz(eye_pitch_rad, eye_yaw_rad, 0.0),
                    1.0,
                );
            }
        }

        // Multi-vertebra cervical spine distribution + calm breathing + speech prosody nods
        let breath = (time_secs * 1.50).sin();
        let prosody_nod = speech_energy * (time_secs * 6.5).sin() * 0.052;
        let prosody_tilt = speech_energy * (time_secs * 3.1).cos() * 0.030;
        let yaw_t = head_yaw_deg.to_radians();
        let pitch_t = (-head_pitch_deg).to_radians() + prosody_nod;
        let roll_t = head_roll_deg.to_radians() + prosody_tilt;

        let spine_shares: [(&str, f32, f32, f32); 6] = [
            ("spine02", 0.05, 0.04 + breath * 0.012, 0.03),
            ("spine01", 0.06, 0.05 + breath * 0.010, 0.04),
            ("neck01", 0.14, 0.14, 0.10),
            ("neck02", 0.18, 0.18, 0.14),
            ("neck03", 0.19, 0.20, 0.18),
            ("head", 0.38, 0.39, 0.51),
        ];
        for (bname, wy, wp, wr) in spine_shares {
            if let Some(bi) = skel.bone_idx(bname) {
                blend_rot(
                    &mut local_rot_delta[bi],
                    mat3_euler_xyz(pitch_t * wp, yaw_t * wy, roll_t * wr),
                    1.0,
                );
            }
        }
        if let Some(cl) = skel.bone_idx("clavicle.L") {
            blend_rot(&mut local_rot_delta[cl], mat3_rot_z(breath * 0.015), 1.0);
            local_trans_delta[cl] = Vec3::new(0.0, breath * 0.011, 0.0);
        }
        if let Some(cr) = skel.bone_idx("clavicle.R") {
            blend_rot(&mut local_rot_delta[cr], mat3_rot_z(-breath * 0.015), 1.0);
            local_trans_delta[cr] = Vec3::new(0.0, breath * 0.011, 0.0);
        }

        let mut bone_mats = vec![Mat4::IDENTITY; n];
        for i in 0..n {
            let bone = &skel.bones[i];
            let parent_mat = bone.parent.map(|p| bone_mats[p]).unwrap_or(Mat4::IDENTITY);
            let r_mat = quat_to_mat3(local_rot_delta[i]);
            let local_mat = Mat4::from_translation(local_trans_delta[i])
                .mul(Mat4::rotate_around_pivot(bone.rest_head, r_mat));
            bone_mats[i] = parent_mat.mul(local_mat);
        }

        let (focus, studio_scale) = self.studio_focus_and_scale(cfg);
        let to_studio = move |p: Vec3| p.sub(focus).scale(studio_scale);

        let mut eye_centers = [Vec3::new(-0.22, 0.14, 0.48), Vec3::new(0.22, 0.14, 0.48)];
        if let Some(el) = skel.bone_idx("eye.L") {
            eye_centers[0] = to_studio(bone_mats[el].transform_point(skel.bones[el].rest_head));
        }
        if let Some(er) = skel.bone_idx("eye.R") {
            eye_centers[1] = to_studio(bone_mats[er].transform_point(skel.bones[er].rest_head));
        }

        let blink_m = blink_l.max(blink_r);
        let mouth_open = (jaw_open + 0.35 * (funnel + smile_l)).clamp(0.0, 1.0);
        (bone_mats, eye_centers, focus, studio_scale, blink_m, mouth_open)
    }

    /// Build static rest-pose GPU-skinned submeshes once per character config change.
    pub fn build_rest_skinned_meshes(&self, cfg: &Cc0CharacterConfig) -> Vec<GpuSkinnedSubMesh> {
        let (focus, studio_scale) = self.studio_focus_and_scale(cfg);
        let rest_bust_cutoff_y = focus.y - (2.35 / studio_scale);
        let inv_scale = 1.0 / studio_scale.max(1e-4);

        let pack_rest_mesh = |pf: &PreFittedMesh,
                              base_rgb: [u8; 3],
                              uses_hair_tint: bool,
                              albedo_override: Option<TextureAsset>,
                              bust_cull: Option<f32>,
                              hair_style_opt: Option<Cc0HairStyle>|
         -> GpuSkinnedSubMesh {
            let v_count = pf.rest_positions.len();
            let rest_fwd_z = pf.seat_head_fwd_offset * inv_scale;
            let mut positions = Vec::with_capacity(v_count);
            for &rp in &pf.rest_positions {
                positions.push(Vec3::new(rp.x, rp.y, rp.z + rest_fwd_z));
            }
            let indices_tri: Vec<[u32; 3]> = if let Some(min_y) = bust_cull {
                pf.indices
                    .iter()
                    .zip(pf.tri_min_rest_y.iter())
                    .filter_map(|(&tri, &ry)| if ry >= min_y { Some(tri) } else { None })
                    .collect()
            } else {
                pf.indices.clone()
            };

            let mut sm = PbrSubMesh::new(
                &pf.name,
                pf.material,
                base_rgb,
                pf.roughness,
                pf.metallic,
                pf.alpha_mode,
                pf.double_sided,
            );
            sm.positions = positions;
            sm.uvs = pf.uvs.clone();
            sm.colors = pf.colors.clone();
            sm.indices = indices_tri;
            sm.recompute_normals();

            // Pre-bake outward welded-normal hair shell offset & hair style shaping in rest space
            if let Some(hair_style) = hair_style_opt {
                let hc = self.head_rest_center;
                let eye_y = self.eye_mid_rest.y;
                let eye_z = self.eye_mid_rest.z;
                let sstep = |e0: f32, e1: f32, x: f32| -> f32 {
                    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
                    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
                };
                let quant = |p: Vec3| -> [i32; 3] {
                    [
                        (p.x * 4000.0).round() as i32,
                        (p.y * 4000.0).round() as i32,
                        (p.z * 4000.0).round() as i32,
                    ]
                };
                let mut welded_n: HashMap<[i32; 3], Vec3> =
                    HashMap::with_capacity(sm.positions.len());
                for i in 0..sm.positions.len() {
                    let k = quant(sm.positions[i]);
                    let entry = welded_n.entry(k).or_insert(Vec3::ZERO);
                    *entry = entry.add(sm.normals[i]);
                }
                for i in 0..sm.positions.len() {
                    let p = sm.positions[i];
                    let n_dir = welded_n
                        .get(&quant(p))
                        .copied()
                        .unwrap_or(sm.normals[i])
                        .normalize();
                    let front_t = (((p.z - eye_z) * studio_scale - 0.08) / 0.35).clamp(0.0, 1.0)
                        * (((p.y - eye_y) * studio_scale - 0.16) / 0.25).clamp(0.0, 1.0);
                    let mut np = p.add(n_dir.scale((0.011 - 0.006 * front_t) * inv_scale));
                    match hair_style {
                        Cc0HairStyle::SidePart => {
                            if (np.y - hc.y) * studio_scale > 0.05 {
                                np.x += 0.012 * inv_scale;
                                let pw = (1.0
                                    - ((((np.x - hc.x) * studio_scale) + 0.14).abs() / 0.28)
                                        .clamp(0.0, 1.0))
                                .max(0.0);
                                np.y += (0.018 * pw) * inv_scale;
                            }
                        }
                        Cc0HairStyle::LongBob => {
                            let pivot_y = eye_y + 0.52 * inv_scale;
                            if np.y < pivot_y {
                                let dz_s = (np.z - eye_z) * studio_scale;
                                let dx_s = (np.x - hc.x).abs() * studio_scale;
                                let fb = sstep(-0.16, 0.04, dz_s) * (1.0 - sstep(0.35, 0.54, dx_s));
                                np.y = pivot_y - (pivot_y - np.y) * (1.0 - 0.66 * fb);
                            }
                        }
                        _ => {}
                    }
                    sm.positions[i] = np;
                }
                sm.recompute_normals();
            }
            sm.recompute_tangents();

            let mut vertices = Vec::with_capacity(sm.positions.len());
            for i in 0..sm.positions.len() {
                let p = sm.positions[i];
                let n = sm
                    .normals
                    .get(i)
                    .copied()
                    .unwrap_or(Vec3::new(0.0, 0.0, 1.0));
                let uv = sm.uvs.get(i).copied().unwrap_or([0.5, 0.5]);
                let t = sm
                    .tangents
                    .get(i)
                    .copied()
                    .unwrap_or([1.0, 0.0, 0.0, 1.0]);
                let c = sm.colors.get(i).copied().unwrap_or([1.0, 1.0, 1.0, 1.0]);
                let inf = pf.influences[i];
                let mut w = inf.weights;
                let mut j = [
                    inf.joints[0] as u32,
                    inf.joints[1] as u32,
                    inf.joints[2] as u32,
                    inf.joints[3] as u32,
                ];
                let sum_w = w[0] + w[1] + w[2] + w[3];
                if sum_w > 1e-5 {
                    let inv_w = 1.0 / sum_w;
                    w[0] *= inv_w;
                    w[1] *= inv_w;
                    w[2] *= inv_w;
                    w[3] *= inv_w;
                } else {
                    j = [0, 0, 0, 0];
                    w = [1.0, 0.0, 0.0, 0.0];
                }
                vertices.push(SkinnedPbrVertex {
                    position: [p.x, p.y, p.z],
                    normal: [n.x, n.y, n.z],
                    uv,
                    tangent: t,
                    color: c,
                    joints: j,
                    weights: w,
                });
            }

            let mut indices = Vec::with_capacity(sm.indices.len() * 3);
            for tri in &sm.indices {
                indices.extend_from_slice(tri);
            }

            let custom_albedo = albedo_override.or_else(|| pf.albedo.clone());
            let is_scanned_asset = custom_albedo.is_some();
            GpuSkinnedSubMesh {
                name: pf.name.clone(),
                vertices,
                indices,
                material: pf.material,
                base_color_rgb: base_rgb,
                uses_hair_tint,
                roughness: pf.roughness,
                metallic: pf.metallic,
                alpha_mode: pf.alpha_mode,
                double_sided: pf.double_sided,
                is_scanned_asset,
                custom_albedo,
                custom_normal: pf.normal.clone(),
            }
        };

        let mut out = Vec::with_capacity(10);
        let chosen_skin = match cfg.skin_style {
            Cc0SkinStyle::Male => self.skin_male.clone().or_else(|| self.skin_female.clone()),
            Cc0SkinStyle::Female => self.skin_female.clone().or_else(|| self.skin_male.clone()),
        };
        let body_cull = if cfg.full_body {
            None
        } else {
            Some(rest_bust_cutoff_y)
        };
        out.push(pack_rest_mesh(
            &self.body,
            [255, 255, 255],
            false,
            chosen_skin,
            body_cull,
            None,
        ));

        if let Some(ref ei) = self.eyes_inner {
            let eye_tex = match cfg.eye_color {
                Cc0EyeColor::Blue => self.eye_blue.clone().or_else(|| self.eye_brown.clone()),
                Cc0EyeColor::Green => self.eye_green.clone().or_else(|| self.eye_brown.clone()),
                Cc0EyeColor::Brown => self.eye_brown.clone(),
            };
            out.push(pack_rest_mesh(ei, [255, 255, 255], false, eye_tex, None, None));
        }
        if let Some(ref ec) = self.eyes_cornea {
            out.push(pack_rest_mesh(ec, [255, 255, 255], false, None, None, None));
        }
        if let Some(ref t) = self.teeth {
            out.push(pack_rest_mesh(t, [255, 255, 255], false, None, None, None));
        }
        if let Some(ref tg) = self.tongue {
            out.push(pack_rest_mesh(tg, [255, 255, 255], false, None, None, None));
        }
        if let Some(ref eb) = self.eyebrow {
            out.push(pack_rest_mesh(eb, cfg.hair_rgb, true, None, None, None));
        }
        if let Some(ref el) = self.eyelashes {
            out.push(pack_rest_mesh(el, [32, 24, 22], false, None, None, None));
        }

        let hair_asset = match cfg.hair_style {
            Cc0HairStyle::None => None,
            Cc0HairStyle::ShortCrop | Cc0HairStyle::SidePart => {
                self.hair_short.as_ref().or(self.hair_bob.as_ref())
            }
            Cc0HairStyle::LongBob => self.hair_bob.as_ref().or(self.hair_short.as_ref()),
            Cc0HairStyle::Afro => self.hair_afro.as_ref().or(self.hair_short.as_ref()),
        };
        if let Some(hair) = hair_asset {
            out.push(pack_rest_mesh(
                hair,
                cfg.hair_rgb,
                true,
                None,
                None,
                Some(cfg.hair_style),
            ));
        }
        if let Some(ref sh) = self.shirt {
            let tint = if self.shirt_is_colored {
                [255, 255, 255]
            } else {
                [66, 84, 114]
            };
            let shirt_cull = if cfg.full_body {
                None
            } else {
                Some(focus.y - (2.40 / studio_scale))
            };
            out.push(pack_rest_mesh(sh, tint, false, None, shirt_cull, None));
        }
        out
    }

    /// Solve 163 bone matrices on CPU (<0.1 ms) premultiplied into studio space for WGSL GPU skinning.
    #[allow(clippy::too_many_arguments)]
    pub fn build_gpu_skinning_frame(
        &self,
        cfg: &Cc0CharacterConfig,
        bs: &ArkIt52Weights,
        gaze: &GazeKinematicsStep,
        head_yaw_deg: f32,
        head_pitch_deg: f32,
        head_roll_deg: f32,
        time_secs: f32,
        speech_energy: f32,
    ) -> GpuSkinningFrame {
        let (bone_mats, eye_centers, focus, studio_scale, blink_m, mouth_open) = self.solve_rig_pose(
            cfg,
            bs,
            gaze,
            head_yaw_deg,
            head_pitch_deg,
            head_roll_deg,
            time_secs,
            speech_energy,
        );
        let studio_from_rest =
            Mat4::from_uniform_scale(studio_scale).mul(Mat4::from_translation(focus.scale(-1.0)));
        let count = bone_mats.len().min(MAX_SKIN_BONES);
        let mut out_mats = Vec::with_capacity(count);
        for bm in bone_mats.iter().take(count) {
            out_mats.push(studio_from_rest.mul(*bm).to_cols_2d());
        }
        GpuSkinningFrame {
            bone_matrices: out_mats,
            eye_centers,
            eye_radius: 0.095,
            blink_m,
            mouth_open,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn build_posed_scene(
        &self,
        cfg: &Cc0CharacterConfig,
        bs: &ArkIt52Weights,
        gaze: &GazeKinematicsStep,
        head_yaw_deg: f32,
        head_pitch_deg: f32,
        head_roll_deg: f32,
        time_secs: f32,
        speech_energy: f32,
    ) -> PbrScene {
        let skel = &self.skeleton;
        let (bone_mats, eye_centers, focus, studio_scale, blink_m, mouth_open) = self.solve_rig_pose(
            cfg,
            bs,
            gaze,
            head_yaw_deg,
            head_pitch_deg,
            head_roll_deg,
            time_secs,
            speech_energy,
        );
        let to_studio = move |p: Vec3| p.sub(focus).scale(studio_scale);
        let rest_bust_cutoff_y = focus.y - (2.35 / studio_scale);

        let head_mat = skel
            .bone_idx("head")
            .map(|bi| bone_mats[bi])
            .unwrap_or(Mat4::IDENTITY);
        let head_fwd = to_studio(head_mat.transform_point(Vec3::new(0.0, 0.0, 1.0)))
            .sub(to_studio(head_mat.transform_point(Vec3::ZERO)))
            .normalize();

        let skin_mesh = |pf: &PreFittedMesh,
                         base_rgb: [u8; 3],
                         albedo_override: Option<TextureAsset>,
                         bust_cull: Option<f32>|
         -> PbrSubMesh {
            let v_count = pf.rest_positions.len();
            let mut positions = Vec::with_capacity(v_count);
            let fwd_off = head_fwd.scale(pf.seat_head_fwd_offset);
            for i in 0..v_count {
                let rp = pf.rest_positions[i];
                let inf = pf.influences[i];
                let mut sp = Vec3::ZERO;
                for k in 0..4 {
                    let w = inf.weights[k];
                    if w > 1e-5 {
                        sp = sp.add(bone_mats[inf.joints[k] as usize].transform_point(rp).scale(w));
                    }
                }
                positions.push(to_studio(sp).add(fwd_off));
            }
            let indices: Vec<[u32; 3]> = if let Some(min_y) = bust_cull {
                pf.indices
                    .iter()
                    .zip(pf.tri_min_rest_y.iter())
                    .filter_map(|(&tri, &ry)| if ry >= min_y { Some(tri) } else { None })
                    .collect()
            } else {
                pf.indices.clone()
            };

            let mut sm = PbrSubMesh::new(
                &pf.name,
                pf.material,
                base_rgb,
                pf.roughness,
                pf.metallic,
                pf.alpha_mode,
                pf.double_sided,
            );
            sm.positions = positions;
            sm.uvs = pf.uvs.clone();
            sm.colors = pf.colors.clone();
            sm.indices = indices;
            sm.custom_albedo = albedo_override.or_else(|| pf.albedo.clone());
            sm.custom_normal = pf.normal.clone();
            sm.is_scanned_asset = sm.custom_albedo.is_some();
            sm.recompute_normals();
            sm.recompute_tangents();
            sm
        };

        let mut submeshes = Vec::with_capacity(10);

        let chosen_skin = match cfg.skin_style {
            Cc0SkinStyle::Male => self.skin_male.clone().or_else(|| self.skin_female.clone()),
            Cc0SkinStyle::Female => self.skin_female.clone().or_else(|| self.skin_male.clone()),
        };
        let body_cull = if cfg.full_body {
            None
        } else {
            Some(rest_bust_cutoff_y)
        };
        submeshes.push(skin_mesh(&self.body, [255, 255, 255], chosen_skin, body_cull));

        if let Some(ref ei) = self.eyes_inner {
            let eye_tex = match cfg.eye_color {
                Cc0EyeColor::Blue => self.eye_blue.clone().or_else(|| self.eye_brown.clone()),
                Cc0EyeColor::Green => self.eye_green.clone().or_else(|| self.eye_brown.clone()),
                Cc0EyeColor::Brown => self.eye_brown.clone(),
            };
            let mut sm = skin_mesh(ei, [255, 255, 255], eye_tex, None);
            for c in &mut sm.colors {
                c[1] = blink_m;
            }
            submeshes.push(sm);
        }
        if let Some(ref ec) = self.eyes_cornea {
            submeshes.push(skin_mesh(ec, [255, 255, 255], None, None));
        }

        if let Some(ref t) = self.teeth {
            let mut sm = skin_mesh(t, [255, 255, 255], None, None);
            for c in &mut sm.colors {
                c[3] = mouth_open;
            }
            submeshes.push(sm);
        }
        if let Some(ref tg) = self.tongue {
            let mut sm = skin_mesh(tg, [255, 255, 255], None, None);
            for c in &mut sm.colors {
                c[3] = mouth_open;
            }
            submeshes.push(sm);
        }
        if let Some(ref eb) = self.eyebrow {
            submeshes.push(skin_mesh(eb, cfg.hair_rgb, None, None));
        }
        if let Some(ref el) = self.eyelashes {
            submeshes.push(skin_mesh(el, [32, 24, 22], None, None));
        }

        let hair_asset = match cfg.hair_style {
            Cc0HairStyle::None => None,
            Cc0HairStyle::ShortCrop | Cc0HairStyle::SidePart => {
                self.hair_short.as_ref().or(self.hair_bob.as_ref())
            }
            Cc0HairStyle::LongBob => self.hair_bob.as_ref().or(self.hair_short.as_ref()),
            Cc0HairStyle::Afro => self.hair_afro.as_ref().or(self.hair_short.as_ref()),
        };
        if let Some(hair) = hair_asset {
            let mut h_sm = skin_mesh(hair, cfg.hair_rgb, None, None);
            let hc = to_studio(head_mat.transform_point(self.head_rest_center));
            let eye_y = 0.5 * (eye_centers[0].y + eye_centers[1].y);
            let eye_z = 0.5 * (eye_centers[0].z + eye_centers[1].z);
            let sstep = |e0: f32, e1: f32, x: f32| -> f32 {
                let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
                t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
            };
            // Weld normals across shared spatial positions so outward hair shell offset never cracks UV seams!
            let quant = |p: Vec3| -> [i32; 3] {
                [
                    (p.x * 4000.0).round() as i32,
                    (p.y * 4000.0).round() as i32,
                    (p.z * 4000.0).round() as i32,
                ]
            };
            let mut welded_n: HashMap<[i32; 3], Vec3> =
                HashMap::with_capacity(h_sm.positions.len());
            for i in 0..h_sm.positions.len() {
                let k = quant(h_sm.positions[i]);
                let entry = welded_n.entry(k).or_insert(Vec3::ZERO);
                *entry = entry.add(h_sm.normals[i]);
            }
            for i in 0..h_sm.positions.len() {
                let p = h_sm.positions[i];
                let n_dir = welded_n
                    .get(&quant(p))
                    .copied()
                    .unwrap_or(h_sm.normals[i])
                    .normalize();
                let front_t = ((p.z - (eye_z + 0.08)) / 0.35).clamp(0.0, 1.0)
                    * ((p.y - (eye_y + 0.16)) / 0.25).clamp(0.0, 1.0);
                let mut np = p.add(n_dir.scale(0.011 - 0.006 * front_t));
                match cfg.hair_style {
                    Cc0HairStyle::SidePart => {
                        if np.y > hc.y + 0.05 {
                            np.x += 0.012;
                            let pw =
                                (1.0 - ((np.x - (hc.x - 0.14)).abs() / 0.28).clamp(0.0, 1.0)).max(0.0);
                            np.y += 0.018 * pw;
                        }
                    }
                    Cc0HairStyle::LongBob => {
                        let pivot_y = eye_y + 0.52;
                        if np.y < pivot_y {
                            let fb = sstep(eye_z - 0.16, eye_z + 0.04, np.z)
                                * (1.0 - sstep(0.35, 0.54, (np.x - hc.x).abs()));
                            np.y = pivot_y - (pivot_y - np.y) * (1.0 - 0.66 * fb);
                        }
                    }
                    _ => {}
                }
                h_sm.positions[i] = np;
            }
            h_sm.recompute_normals();
            h_sm.recompute_tangents();
            submeshes.push(h_sm);
        }

        if let Some(ref sh) = self.shirt {
            let tint = if self.shirt_is_colored {
                [255, 255, 255]
            } else {
                [66, 84, 114]
            };
            let shirt_cull = if cfg.full_body {
                None
            } else {
                Some(focus.y - (2.40 / studio_scale))
            };
            submeshes.push(skin_mesh(sh, tint, None, shirt_cull));
        }

        let _ = self.eye_mid_rest;
        PbrScene {
            submeshes,
            eye_centers,
            eye_radius: 0.095,
        }
    }
}
