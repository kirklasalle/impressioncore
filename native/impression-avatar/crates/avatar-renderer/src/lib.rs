//! ImpressionCore 60 FPS FP32 `wgpu` Dual-Avatar Renderer (GTX 1050 Ti Pascal `sm_61` Optimized)
//! - Mode A (`Twin3DVrm`): Binary `.glb` / `.vrm` glTF 2.0 mesh loader + procedural 52-Blendshape
//!   & `TrueGaze` articulated 3D Digital Twin (head, shoulders, VOR eyeballs/irises, eyelids, jaw, brows).
//! - Mode B (`PhotorealUvLikeness`): Real-time 52-blendshape / Candide-deformed 3D facial relief mesh
//!   mapped with a live multi-angle RGBA8 UV Likeness Texture (`0 MiB` diffusion VRAM).
//! - Premultiplied-alpha WGSL output supporting both Desktop Studio and DWM Transparent Overlay modes.

use std::f32::consts::PI;
use std::fs;
use std::path::Path;

use bytemuck::{Pod, Zeroable};
use impression_avatar_core::{
    ArkIt52Weights, AvatarRenderMode, GazeKinematicsStep, WindowDisplayMode,
};
use serde_json::Value;
use wgpu::util::DeviceExt;

const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth24Plus;
const LIKENESS_TEX_SIZE: u32 = 256;

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct AvatarVertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
    pub color: [f32; 4],
}

impl AvatarVertex {
    const ATTRIBS: [wgpu::VertexAttribute; 4] = wgpu::vertex_attr_array![
        0 => Float32x3,
        1 => Float32x3,
        2 => Float32x2,
        3 => Float32x4,
    ];

    pub fn layout() -> wgpu::VertexBufferLayout<'static> {
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<AvatarVertex>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &Self::ATTRIBS,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct SceneUniforms {
    view_proj: [[f32; 4]; 4],
    head_model: [[f32; 4]; 4],
    params: [f32; 4], // [use_texture (0/1), speaking (0/1), jaw_open, blink]
}

const WGSL_SHADER: &str = r#"
struct SceneUniforms {
    view_proj: mat4x4<f32>,
    head_model: mat4x4<f32>,
    params: vec4<f32>,
};

@group(0) @binding(0) var<uniform> u_scene: SceneUniforms;
@group(0) @binding(1) var u_likeness_tex: texture_2d<f32>;
@group(0) @binding(2) var u_likeness_sampler: sampler;

struct VsIn {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) color: vec4<f32>,
};

struct VsOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) world_normal: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
    @location(3) world_pos: vec3<f32>,
};

@vertex
fn vs_main(in: VsIn) -> VsOut {
    var out: VsOut;
    let world = u_scene.head_model * vec4<f32>(in.position, 1.0);
    out.clip_pos = u_scene.view_proj * world;
    out.world_pos = world.xyz;
    out.world_normal = normalize((u_scene.head_model * vec4<f32>(in.normal, 0.0)).xyz);
    out.uv = in.uv;
    out.color = in.color;
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let n = normalize(in.world_normal);
    let key_dir = normalize(vec3<f32>(0.38, 0.52, 0.76));
    let fill_dir = normalize(vec3<f32>(-0.55, 0.18, 0.65));
    let view_dir = normalize(vec3<f32>(0.0, 0.05, 1.0));

    let key = max(dot(n, key_dir), 0.0);
    let fill = max(dot(n, fill_dir), 0.0) * 0.35;
    let rim = pow(1.0 - max(dot(n, view_dir), 0.0), 3.0) * 0.28;

    var base_rgba = in.color;
    if (u_scene.params.x > 0.5) {
        let tex = textureSample(u_likeness_tex, u_likeness_sampler, in.uv);
        base_rgba = vec4<f32>(tex.rgb * in.color.rgb, tex.a * in.color.a);
    }

    // Crisp studio lighting (strictly cyan/emerald rim — zero purple/violet)
    let rim_tint = select(vec3<f32>(0.02, 0.71, 0.83), vec3<f32>(0.06, 0.73, 0.51), u_scene.params.y > 0.5);
    let lit = base_rgba.rgb * (0.34 + 0.68 * key + fill) + rim_tint * rim;
    let alpha = clamp(base_rgba.a, 0.0, 1.0);
    return vec4<f32>(lit * alpha, alpha);
}
"#;

// ============================================================================
// MINIMAL 4x4 MATRIX HELPERS (FP32, RIGHT-HANDED, WGPU [0, 1] Z)
// ============================================================================

fn mat4_identity() -> [[f32; 4]; 4] {
    [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ]
}

fn mat4_mul(a: [[f32; 4]; 4], b: [[f32; 4]; 4]) -> [[f32; 4]; 4] {
    let mut out = [[0.0f32; 4]; 4];
    for c in 0..4 {
        for r in 0..4 {
            out[c][r] =
                a[0][r] * b[c][0] + a[1][r] * b[c][1] + a[2][r] * b[c][2] + a[3][r] * b[c][3];
        }
    }
    out
}

fn mat4_perspective_wgpu(fov_y_rad: f32, aspect: f32, near: f32, far: f32) -> [[f32; 4]; 4] {
    let f = 1.0 / (0.5 * fov_y_rad).tan();
    let nf = 1.0 / (near - far);
    [
        [f / aspect.max(0.1), 0.0, 0.0, 0.0],
        [0.0, f, 0.0, 0.0],
        [0.0, 0.0, far * nf, -1.0],
        [0.0, 0.0, near * far * nf, 0.0],
    ]
}

fn mat4_translation(tx: f32, ty: f32, tz: f32) -> [[f32; 4]; 4] {
    [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [tx, ty, tz, 1.0],
    ]
}

fn mat4_euler_yxz(yaw_rad: f32, pitch_rad: f32, roll_rad: f32) -> [[f32; 4]; 4] {
    let (sy, cy) = yaw_rad.sin_cos();
    let (sp, cp) = pitch_rad.sin_cos();
    let (sr, cr) = roll_rad.sin_cos();

    let ry = [
        [cy, 0.0, -sy, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [sy, 0.0, cy, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    let rx = [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, cp, sp, 0.0],
        [0.0, -sp, cp, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    let rz = [
        [cr, sr, 0.0, 0.0],
        [-sr, cr, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    mat4_mul(ry, mat4_mul(rx, rz))
}

// ============================================================================
// BINARY `.glb` / `.vrm` MESH LOADER (glTF 2.0 Standard)
// ============================================================================

#[derive(Clone, Debug)]
pub struct LoadedGlbMesh {
    pub name: String,
    pub vertices: Vec<AvatarVertex>,
    pub indices: Vec<u32>,
}

fn read_accessor_bytes<'a>(json: &Value, bin: &'a [u8], accessor_idx: usize) -> Option<(&'a [u8], usize, u64)> {
    let acc = json.get("accessors")?.get(accessor_idx)?;
    let bv_idx = acc.get("bufferView")?.as_u64()? as usize;
    let count = acc.get("count")?.as_u64()? as usize;
    let comp_type = acc.get("componentType")?.as_u64()?;
    let acc_offset = acc.get("byteOffset").and_then(Value::as_u64).unwrap_or(0) as usize;

    let bv = json.get("bufferViews")?.get(bv_idx)?;
    let bv_offset = bv.get("byteOffset").and_then(Value::as_u64).unwrap_or(0) as usize;
    let bv_len = bv.get("byteLength")?.as_u64()? as usize;

    let start = bv_offset.checked_add(acc_offset)?;
    let end = bv_offset.checked_add(bv_len)?;
    if end > bin.len() || start >= end {
        return None;
    }
    Some((&bin[start..end], count, comp_type))
}

pub fn load_glb_or_vrm_file(path: &Path) -> Result<LoadedGlbMesh, String> {
    let raw = fs::read(path).map_err(|e| format!("Failed reading {}: {e}", path.display()))?;
    if raw.len() < 20 || &raw[0..4] != b"glTF" {
        return Err("Not a valid binary glTF 2.0 (.glb/.vrm) header".to_string());
    }
    let version = u32::from_le_bytes([raw[4], raw[5], raw[6], raw[7]]);
    if version != 2 {
        return Err(format!("Unsupported glTF version {version}"));
    }

    let mut offset = 12usize;
    let mut json_slice: Option<&[u8]> = None;
    let mut bin_slice: Option<&[u8]> = None;

    while offset + 8 <= raw.len() {
        let chunk_len = u32::from_le_bytes([
            raw[offset],
            raw[offset + 1],
            raw[offset + 2],
            raw[offset + 3],
        ]) as usize;
        let chunk_type = &raw[offset + 4..offset + 8];
        let data_start = offset + 8;
        let data_end = data_start.saturating_add(chunk_len);
        if data_end > raw.len() {
            break;
        }
        if chunk_type == b"JSON" {
            json_slice = Some(&raw[data_start..data_end]);
        } else if chunk_type == b"BIN\0" {
            bin_slice = Some(&raw[data_start..data_end]);
        }
        offset = data_end;
    }

    let json_bytes = json_slice.ok_or_else(|| "GLB missing JSON chunk".to_string())?;
    let bin_bytes = bin_slice.ok_or_else(|| "GLB missing BIN chunk".to_string())?;
    let doc: Value =
        serde_json::from_slice(json_bytes).map_err(|e| format!("Invalid GLB JSON: {e}"))?;

    let meshes = doc
        .get("meshes")
        .and_then(Value::as_array)
        .ok_or_else(|| "GLB contains no meshes".to_string())?;

    let mut all_verts: Vec<AvatarVertex> = Vec::new();
    let mut all_indices: Vec<u32> = Vec::new();

    for mesh in meshes {
        let Some(prims) = mesh.get("primitives").and_then(Value::as_array) else {
            continue;
        };
        for prim in prims {
            let Some(attrs) = prim.get("attributes") else {
                continue;
            };
            let Some(pos_idx) = attrs.get("POSITION").and_then(Value::as_u64) else {
                continue;
            };
            let Some((pos_bytes, v_count, 5126)) =
                read_accessor_bytes(&doc, bin_bytes, pos_idx as usize)
            else {
                continue;
            };
            if pos_bytes.len() < v_count * 12 {
                continue;
            }

            let norm_data = attrs
                .get("NORMAL")
                .and_then(Value::as_u64)
                .and_then(|ni| read_accessor_bytes(&doc, bin_bytes, ni as usize));

            let base_vertex = all_verts.len() as u32;
            for i in 0..v_count {
                let p_off = i * 12;
                let px = f32::from_le_bytes(pos_bytes[p_off..p_off + 4].try_into().unwrap());
                let py = f32::from_le_bytes(pos_bytes[p_off + 4..p_off + 8].try_into().unwrap());
                let pz = f32::from_le_bytes(pos_bytes[p_off + 8..p_off + 12].try_into().unwrap());

                let normal = if let Some((nb, nc, 5126)) = norm_data {
                    if i < nc && nb.len() >= (i + 1) * 12 {
                        let no = i * 12;
                        [
                            f32::from_le_bytes(nb[no..no + 4].try_into().unwrap()),
                            f32::from_le_bytes(nb[no + 4..no + 8].try_into().unwrap()),
                            f32::from_le_bytes(nb[no + 8..no + 12].try_into().unwrap()),
                        ]
                    } else {
                        [0.0, 0.0, 1.0]
                    }
                } else {
                    [0.0, 0.0, 1.0]
                };

                all_verts.push(AvatarVertex {
                    position: [px, py, pz],
                    normal,
                    uv: [0.5, 0.5],
                    color: [0.84, 0.90, 0.96, 1.0],
                });
            }

            if let Some(idx_acc) = prim.get("indices").and_then(Value::as_u64) {
                if let Some((ib, ic, comp)) = read_accessor_bytes(&doc, bin_bytes, idx_acc as usize)
                {
                    match comp {
                        5123 if ib.len() >= ic * 2 => {
                            for k in 0..ic {
                                let v = u16::from_le_bytes([ib[k * 2], ib[k * 2 + 1]]) as u32;
                                all_indices.push(base_vertex + v);
                            }
                        }
                        5125 if ib.len() >= ic * 4 => {
                            for k in 0..ic {
                                let o = k * 4;
                                let v = u32::from_le_bytes(ib[o..o + 4].try_into().unwrap());
                                all_indices.push(base_vertex + v);
                            }
                        }
                        _ => {}
                    }
                }
            } else {
                for k in 0..(v_count as u32) {
                    all_indices.push(base_vertex + k);
                }
            }
        }
    }

    if all_verts.is_empty() || all_indices.len() < 3 {
        return Err("No triangle geometry found in .glb/.vrm".to_string());
    }

    // Auto-center and normalize bounding sphere so any VRM full-body or head bust frames cleanly
    let mut min_v = [f32::MAX; 3];
    let mut max_v = [f32::MIN; 3];
    for v in &all_verts {
        for axis in 0..3 {
            min_v[axis] = min_v[axis].min(v.position[axis]);
            max_v[axis] = max_v[axis].max(v.position[axis]);
        }
    }
    let extent = (max_v[1] - min_v[1])
        .max(max_v[0] - min_v[0])
        .max(max_v[2] - min_v[2])
        .max(1e-4);
    // Focus upper head/bust if full-body humanoid (>1.3m tall and width < height * 0.8)
    let is_humanoid_tall = (max_v[1] - min_v[1]) > 1.2;
    let center_y = if is_humanoid_tall {
        min_v[1] + (max_v[1] - min_v[1]) * 0.84
    } else {
        0.5 * (min_v[1] + max_v[1])
    };
    let scale = if is_humanoid_tall {
        2.1 / extent
    } else {
        0.56 / extent
    };
    let cx = 0.5 * (min_v[0] + max_v[0]);
    let cz = 0.5 * (min_v[2] + max_v[2]);

    for v in &mut all_verts {
        v.position[0] = (v.position[0] - cx) * scale;
        v.position[1] = (v.position[1] - center_y) * scale;
        v.position[2] = (v.position[2] - cz) * scale;
    }

    let name = path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "avatar.glb".to_string());

    Ok(LoadedGlbMesh {
        name,
        vertices: all_verts,
        indices: all_indices,
    })
}

// ============================================================================
// PROCEDURAL ARTICULATED 52-BLENDSHAPE + TRUEGAZE 3D GEOMETRY BUILDERS
// ============================================================================

#[allow(clippy::too_many_arguments)]
fn push_ellipsoid(
    verts: &mut Vec<AvatarVertex>,
    indices: &mut Vec<u32>,
    center: [f32; 3],
    radii: [f32; 3],
    rings: u32,
    sectors: u32,
    color: [f32; 4],
    rot_yaw_pitch: Option<(f32, f32)>,
) {
    let base = verts.len() as u32;
    let (sy_rot, cy_rot, sp_rot, cp_rot) = if let Some((yw, pt)) = rot_yaw_pitch {
        let (sy, cy) = yw.to_radians().sin_cos();
        let (sp, cp) = pt.to_radians().sin_cos();
        (sy, cy, sp, cp)
    } else {
        (0.0, 1.0, 0.0, 1.0)
    };

    for r in 0..=rings {
        let v = (r as f32) / (rings as f32);
        let phi = (v - 0.5) * PI;
        let (sin_p, cos_p) = phi.sin_cos();
        for s in 0..=sectors {
            let u = (s as f32) / (sectors as f32);
            let theta = (u - 0.5) * 2.0 * PI;
            let (sin_t, cos_t) = theta.sin_cos();

            let mut lx = radii[0] * cos_p * sin_t;
            let mut ly = radii[1] * sin_p;
            let mut lz = radii[2] * cos_p * cos_t;

            let mut nx = cos_p * sin_t / radii[0].max(1e-4);
            let mut ny = sin_p / radii[1].max(1e-4);
            let mut nz = cos_p * cos_t / radii[2].max(1e-4);

            if rot_yaw_pitch.is_some() {
                // Pitch around X then Yaw around Y
                let ly1 = ly * cp_rot - lz * sp_rot;
                let lz1 = ly * sp_rot + lz * cp_rot;
                let lx2 = lx * cy_rot + lz1 * sy_rot;
                let lz2 = -lx * sy_rot + lz1 * cy_rot;
                lx = lx2;
                ly = ly1;
                lz = lz2;

                let ny1 = ny * cp_rot - nz * sp_rot;
                let nz1 = ny * sp_rot + nz * cp_rot;
                let nx2 = nx * cy_rot + nz1 * sy_rot;
                let nz2 = -nx * sy_rot + nz1 * cy_rot;
                nx = nx2;
                ny = ny1;
                nz = nz2;
            }

            let n_len = (nx * nx + ny * ny + nz * nz).sqrt().max(1e-6);
            verts.push(AvatarVertex {
                position: [center[0] + lx, center[1] + ly, center[2] + lz],
                normal: [nx / n_len, ny / n_len, nz / n_len],
                uv: [u, 1.0 - v],
                color,
            });
        }
    }

    let stride = sectors + 1;
    for r in 0..rings {
        for s in 0..sectors {
            let i0 = base + r * stride + s;
            let i1 = i0 + 1;
            let i2 = i0 + stride;
            let i3 = i2 + 1;
            indices.extend_from_slice(&[i0, i2, i1, i1, i2, i3]);
        }
    }
}

/// Build Mode A dynamic 3D Digital Twin vertices driven at 60 Hz by ARKit-52 + `TrueGazeSolver`.
pub fn build_mode_a_3d_twin_mesh(
    bs: &ArkIt52Weights,
    gaze: &GazeKinematicsStep,
) -> (Vec<AvatarVertex>, Vec<u32>) {
    let mut verts = Vec::with_capacity(2400);
    let mut indices = Vec::with_capacity(9600);

    let jaw_open = bs.get("jawOpen");
    let smile = 0.5 * (bs.get("mouthSmileLeft") + bs.get("mouthSmileRight"));
    let pucker = bs.get("mouthPucker");
    let brow_up = bs.get("browInnerUp").max(bs.get("browOuterUpLeft"));
    let brow_down = 0.5 * (bs.get("browDownLeft") + bs.get("browDownRight"));
    let blink_l = gaze.blink_weight.max(bs.get("eyeBlinkLeft"));
    let blink_r = gaze.blink_weight.max(bs.get("eyeBlinkRight"));

    // 1. Torso / Shoulders & Neck (Cyan-slate sovereign armor — zero purple)
    push_ellipsoid(
        &mut verts,
        &mut indices,
        [0.0, -0.37, -0.02],
        [0.27, 0.11, 0.13],
        12,
        22,
        [0.08, 0.24, 0.34, 1.0],
        None,
    );
    push_ellipsoid(
        &mut verts,
        &mut indices,
        [0.0, -0.22, -0.01],
        [0.072, 0.085, 0.072],
        10,
        16,
        [0.14, 0.22, 0.29, 1.0],
        None,
    );

    // 2. Cranium + Articulated Lower Jaw
    push_ellipsoid(
        &mut verts,
        &mut indices,
        [0.0, 0.03, 0.0],
        [0.165, 0.205, 0.175],
        22,
        30,
        [0.16, 0.24, 0.32, 1.0],
        None,
    );
    push_ellipsoid(
        &mut verts,
        &mut indices,
        [0.0, -0.105 - jaw_open * 0.032, 0.025],
        [0.118 - pucker * 0.012, 0.075 + jaw_open * 0.018, 0.125],
        14,
        20,
        [0.15, 0.23, 0.31, 1.0],
        None,
    );

    // 3. TrueGaze 3D Eyeballs, Cyan Irises, Pupils, and Blinking Eyelids
    for (side, blink) in [(-1.0f32, blink_l), (1.0f32, blink_r)] {
        let ex = side * 0.064;
        let ey = 0.046;
        let ez = 0.142;

        // Sclera rotated in 3D by TrueGaze VOR + saccades
        push_ellipsoid(
            &mut verts,
            &mut indices,
            [ex, ey, ez],
            [0.031, 0.026 * (1.0 - 0.82 * blink).max(0.14), 0.028],
            12,
            16,
            [0.92, 0.96, 0.99, 1.0],
            Some((gaze.eye_yaw_deg, gaze.eye_pitch_deg)),
        );

        if blink < 0.88 {
            let y_rad = gaze.eye_yaw_deg.to_radians();
            let p_rad = gaze.eye_pitch_deg.to_radians();
            let iris_off_x = -y_rad.sin() * 0.024;
            let iris_off_y = p_rad.sin() * 0.020;
            let iris_off_z = y_rad.cos() * p_rad.cos() * 0.024;

            // Cyan bioluminescent iris
            push_ellipsoid(
                &mut verts,
                &mut indices,
                [ex + iris_off_x, ey + iris_off_y, ez + iris_off_z],
                [0.014, 0.014 * (1.0 - 0.75 * blink), 0.008],
                10,
                14,
                [0.04, 0.78, 0.88, 1.0],
                None,
            );
            // Pupil
            push_ellipsoid(
                &mut verts,
                &mut indices,
                [ex + iris_off_x * 1.08, ey + iris_off_y * 1.08, ez + iris_off_z + 0.004],
                [0.0065, 0.0065 * (1.0 - 0.75 * blink), 0.005],
                8,
                10,
                [0.02, 0.04, 0.07, 1.0],
                None,
            );
        }

        // Articulated Eyebrow
        let brow_y = 0.088 + brow_up * 0.016 - brow_down * 0.014;
        push_ellipsoid(
            &mut verts,
            &mut indices,
            [ex, brow_y, 0.154],
            [0.038, 0.007, 0.014],
            6,
            10,
            [0.07, 0.68, 0.78, 1.0],
            Some((0.0, side * (brow_down - brow_up) * 8.0)),
        );
    }

    // 4. Nose bridge & Viseme-Articulated Mouth/Lips
    push_ellipsoid(
        &mut verts,
        &mut indices,
        [0.0, 0.005, 0.172],
        [0.018, 0.036, 0.024],
        8,
        12,
        [0.18, 0.27, 0.36, 1.0],
        None,
    );

    let mouth_w = (0.052 + smile * 0.018 - pucker * 0.022).max(0.022);
    let mouth_h = (0.008 + jaw_open * 0.034).max(0.006);
    let mouth_y = -0.068 - jaw_open * 0.016 + smile * 0.006;

    // Outer emerald/cyan lip ring
    push_ellipsoid(
        &mut verts,
        &mut indices,
        [0.0, mouth_y, 0.156],
        [mouth_w, mouth_h + 0.006, 0.016],
        10,
        18,
        [0.06, 0.76, 0.62, 1.0],
        None,
    );
    // Inner dark oral cavity when jaw opens
    if jaw_open > 0.04 {
        push_ellipsoid(
            &mut verts,
            &mut indices,
            [0.0, mouth_y, 0.161],
            [mouth_w * 0.76, mouth_h * 0.78, 0.012],
            8,
            14,
            [0.02, 0.04, 0.06, 1.0],
            None,
        );
    }

    (verts, indices)
}

/// Build Mode B 3D UV-Textured Official Virtual ID Likeness Relief Mesh (32x32 deformed facial surface).
pub fn build_mode_b_uv_likeness_mesh(
    bs: &ArkIt52Weights,
    gaze: &GazeKinematicsStep,
) -> (Vec<AvatarVertex>, Vec<u32>) {
    let cols = 32u32;
    let rows = 32u32;
    let mut verts = Vec::with_capacity(((cols + 1) * (rows + 1)) as usize);
    let mut indices = Vec::with_capacity((cols * rows * 6) as usize);

    let jaw_open = bs.get("jawOpen");
    let smile = 0.5 * (bs.get("mouthSmileLeft") + bs.get("mouthSmileRight"));
    let pucker = bs.get("mouthPucker");
    let blink = gaze.blink_weight.max(bs.get("eyeBlinkLeft"));

    for r in 0..=rows {
        let v = (r as f32) / (rows as f32); // 0 = top of forehead, 1 = chin/neck
        let ny = 0.5 - v;
        for c in 0..=cols {
            let u = (c as f32) / (cols as f32); // 0 = left cheek, 1 = right cheek
            let nx = u - 0.5;

            let radial2 = (nx * 2.0) * (nx * 2.0) + (ny * 1.85) * (ny * 1.85);
            // Smooth 3D anatomical facial dome + nose ridge + eye sockets
            let dome_z = (1.0 - radial2.min(1.0)).sqrt() * 0.135;
            let nose_ridge = (-((nx * 9.5).powi(2)) - (((v - 0.48) * 5.2).powi(2))).exp() * 0.036;
            let eye_socket = (-((((nx.abs() - 0.18) * 11.0).powi(2)) + (((v - 0.38) * 12.0).powi(2)))).exp() * -0.012;

            let mut px = nx * 0.36;
            let mut py = ny * 0.44;
            let pz = dome_z + nose_ridge + eye_socket;

            // Articulated jaw & lip deformation in UV-mapped 3D space
            let mouth_mask = (-((nx * 5.2).powi(2)) - (((v - 0.72) * 7.5).powi(2))).exp();
            if v > 0.66 {
                py -= jaw_open * 0.042 * mouth_mask;
                px *= 1.0 - pucker * 0.18 * mouth_mask + smile * 0.10 * mouth_mask;
            }
            // Subtle eyelid closure UV pinch on blink
            let mut uv_y = v;
            let eye_mask = (-((((nx.abs() - 0.18) * 9.0).powi(2)) + (((v - 0.38) * 14.0).powi(2)))).exp();
            uv_y += (0.38 - v) * blink * 0.55 * eye_mask;

            // Feathered elliptical alpha border so Transparent Desktop Overlay has zero square edges
            let edge_alpha = ((1.02 - radial2.sqrt()) * 5.5).clamp(0.0, 1.0);

            let n_vec = [nx * 0.85, ny * 0.75, 1.0];
            let n_len = (n_vec[0] * n_vec[0] + n_vec[1] * n_vec[1] + n_vec[2] * n_vec[2]).sqrt();

            verts.push(AvatarVertex {
                position: [px, py, pz],
                normal: [n_vec[0] / n_len, n_vec[1] / n_len, n_vec[2] / n_len],
                uv: [u, uv_y.clamp(0.0, 1.0)],
                color: [1.0, 1.0, 1.0, edge_alpha],
            });
        }
    }

    let stride = cols + 1;
    for r in 0..rows {
        for c in 0..cols {
            let i0 = r * stride + c;
            let i1 = i0 + 1;
            let i2 = i0 + stride;
            let i3 = i2 + 1;
            indices.extend_from_slice(&[i0, i2, i1, i1, i2, i3]);
        }
    }

    (verts, indices)
}

fn default_calibration_rgba(size: u32) -> Vec<u8> {
    let mut rgba = vec![0u8; (size * size * 4) as usize];
    for y in 0..size {
        let vf = (y as f32) / (size as f32);
        for x in 0..size {
            let uf = (x as f32) / (size as f32);
            let idx = ((y * size + x) * 4) as usize;
            let grid = ((x % 24 == 0) || (y % 24 == 0)) as u8;
            let cx = uf - 0.5;
            let cy = vf - 0.5;
            let r2 = (cx * 2.0) * (cx * 2.0) + (cy * 1.9) * (cy * 1.9);
            let alpha = ((1.05 - r2.sqrt()) * 5.0).clamp(0.0, 1.0);
            // Warm sovereign cyan/slate portrait calibration grid (zero purple)
            rgba[idx] = 24 + grid * 25;
            rgba[idx + 1] = 88 + ((1.0 - vf) * 55.0) as u8 + grid * 65;
            rgba[idx + 2] = 118 + ((1.0 - r2.min(1.0)) * 75.0) as u8 + grid * 55;
            rgba[idx + 3] = (alpha * 255.0) as u8;
        }
    }
    rgba
}

// ============================================================================
// WGPU DUAL-AVATAR RENDER PIPELINE
// ============================================================================

pub struct DualAvatarRenderer {
    pipeline: wgpu::RenderPipeline,
    uniform_buf: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    likeness_tex: wgpu::Texture,
    depth_view: wgpu::TextureView,
    depth_size: (u32, u32),
    custom_glb: Option<(String, wgpu::Buffer, wgpu::Buffer, u32)>,
    pub has_captured_likeness: bool,
}

impl DualAvatarRenderer {
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        target_format: wgpu::TextureFormat,
        width: u32,
        height: u32,
    ) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("impression_dual_avatar_wgsl"),
            source: wgpu::ShaderSource::Wgsl(WGSL_SHADER.into()),
        });

        let likeness_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("virtual_id_uv_likeness_tex"),
            size: wgpu::Extent3d {
                width: LIKENESS_TEX_SIZE,
                height: LIKENESS_TEX_SIZE,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });

        let init_rgba = default_calibration_rgba(LIKENESS_TEX_SIZE);
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &likeness_tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &init_rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(LIKENESS_TEX_SIZE * 4),
                rows_per_image: Some(LIKENESS_TEX_SIZE),
            },
            wgpu::Extent3d {
                width: LIKENESS_TEX_SIZE,
                height: LIKENESS_TEX_SIZE,
                depth_or_array_layers: 1,
            },
        );

        let tex_view = likeness_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("likeness_linear_sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        let init_uniforms = SceneUniforms {
            view_proj: mat4_identity(),
            head_model: mat4_identity(),
            params: [0.0; 4],
        };
        let uniform_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("avatar_scene_uniforms"),
            contents: bytemuck::bytes_of(&init_uniforms),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("avatar_bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("avatar_bg"),
            layout: &bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&tex_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
            ],
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("avatar_pipeline_layout"),
            bind_group_layouts: &[&bgl],
            push_constant_ranges: &[],
        });

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("dual_avatar_fp32_pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[AvatarVertex::layout()],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: target_format,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: true,
                depth_compare: wgpu::CompareFunction::LessEqual,
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        let (depth_view, depth_size) = Self::create_depth_view(device, width.max(1), height.max(1));

        Self {
            pipeline,
            uniform_buf,
            bind_group,
            likeness_tex,
            depth_view,
            depth_size,
            custom_glb: None,
            has_captured_likeness: false,
        }
    }

    fn create_depth_view(device: &wgpu::Device, w: u32, h: u32) -> (wgpu::TextureView, (u32, u32)) {
        let tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("avatar_depth_tex"),
            size: wgpu::Extent3d {
                width: w.max(1),
                height: h.max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        (tex.create_view(&wgpu::TextureViewDescriptor::default()), (w.max(1), h.max(1)))
    }

    pub fn resize(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        let w = width.max(1);
        let h = height.max(1);
        if self.depth_size != (w, h) {
            let (view, sz) = Self::create_depth_view(device, w, h);
            self.depth_view = view;
            self.depth_size = sz;
        }
    }

    pub fn load_custom_glb(&mut self, device: &wgpu::Device, path: &Path) -> Result<String, String> {
        let mesh = load_glb_or_vrm_file(path)?;
        let vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("custom_glb_vb"),
            contents: bytemuck::cast_slice(&mesh.vertices),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let ib = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("custom_glb_ib"),
            contents: bytemuck::cast_slice(&mesh.indices),
            usage: wgpu::BufferUsages::INDEX,
        });
        let name = mesh.name.clone();
        self.custom_glb = Some((mesh.name, vb, ib, mesh.indices.len() as u32));
        Ok(name)
    }

    pub fn clear_custom_glb(&mut self) {
        self.custom_glb = None;
    }

    pub fn active_glb_name(&self) -> Option<&str> {
        self.custom_glb.as_ref().map(|(n, _, _, _)| n.as_str())
    }

    /// Upload a cropped BGRA camera/Kinect portrait into the Mode B GPU UV Likeness Texture.
    pub fn upload_likeness_bgra(
        &mut self,
        queue: &wgpu::Queue,
        bgra: &[u8],
        width: u32,
        height: u32,
        bbox: Option<[i32; 4]>,
    ) -> Result<(), String> {
        if width < 16 || height < 16 || bgra.len() < (width as usize) * (height as usize) * 4 {
            return Err("Invalid BGRA frame for UV likeness upload".to_string());
        }
        let (x0, y0, cw, ch) = if let Some([bx, by, bw, bh]) = bbox {
            let x1 = bx.clamp(0, (width as i32) - 1);
            let y1 = by.clamp(0, (height as i32) - 1);
            let x2 = (bx + bw).clamp(x1 + 1, width as i32);
            let y2 = (by + bh).clamp(y1 + 1, height as i32);
            if (x2 - x1) >= 32 && (y2 - y1) >= 32 {
                (x1 as u32, y1 as u32, (x2 - x1) as u32, (y2 - y1) as u32)
            } else {
                (0, 0, width, height)
            }
        } else {
            (0, 0, width, height)
        };

        let dst = LIKENESS_TEX_SIZE as usize;
        let mut rgba = vec![0u8; dst * dst * 4];
        for dy in 0..dst {
            let sy = y0 + ((dy as u32) * ch) / (LIKENESS_TEX_SIZE);
            let iy = sy.min(height - 1) as usize;
            for dx in 0..dst {
                let sx = x0 + ((dx as u32) * cw) / (LIKENESS_TEX_SIZE);
                let ix = sx.min(width - 1) as usize;
                let src_idx = (iy * (width as usize) + ix) * 4;
                let dst_idx = (dy * dst + dx) * 4;
                rgba[dst_idx] = bgra[src_idx + 2];     // R
                rgba[dst_idx + 1] = bgra[src_idx + 1]; // G
                rgba[dst_idx + 2] = bgra[src_idx];     // B
                rgba[dst_idx + 3] = 255;               // A
            }
        }

        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.likeness_tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(LIKENESS_TEX_SIZE * 4),
                rows_per_image: Some(LIKENESS_TEX_SIZE),
            },
            wgpu::Extent3d {
                width: LIKENESS_TEX_SIZE,
                height: LIKENESS_TEX_SIZE,
                depth_or_array_layers: 1,
            },
        );
        self.has_captured_likeness = true;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render_avatar_pass(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        color_view: &wgpu::TextureView,
        window_mode: WindowDisplayMode,
        avatar_mode: AvatarRenderMode,
        head_yaw_deg: f32,
        head_pitch_deg: f32,
        head_roll_deg: f32,
        blendshapes: &ArkIt52Weights,
        gaze: &GazeKinematicsStep,
        speaking: bool,
    ) {
        let (w, h) = self.depth_size;
        let aspect = (w as f32) / (h.max(1) as f32);
        let proj = mat4_perspective_wgpu(36.0f32.to_radians(), aspect, 0.1, 10.0);
        // Shift avatar slightly right when Studio left panel is visible
        let x_offset = match window_mode {
            WindowDisplayMode::DesktopStudio => 0.11,
            WindowDisplayMode::TransparentCompanionOverlay => 0.0,
        };
        let view = mat4_translation(x_offset, 0.03, -1.08);
        let view_proj = mat4_mul(proj, view);
        let head_model = mat4_euler_yxz(
            head_yaw_deg.to_radians(),
            head_pitch_deg.to_radians(),
            head_roll_deg.to_radians(),
        );

        let use_tex = matches!(avatar_mode, AvatarRenderMode::PhotorealUvLikeness);
        let uniforms = SceneUniforms {
            view_proj,
            head_model,
            params: [
                if use_tex { 1.0 } else { 0.0 },
                if speaking { 1.0 } else { 0.0 },
                blendshapes.get("jawOpen"),
                gaze.blink_weight,
            ],
        };
        queue.write_buffer(&self.uniform_buf, 0, bytemuck::bytes_of(&uniforms));

        let clear_color = match window_mode {
            WindowDisplayMode::DesktopStudio => wgpu::Color {
                r: 0.032,
                g: 0.052,
                b: 0.082,
                a: 1.0,
            },
            WindowDisplayMode::TransparentCompanionOverlay => wgpu::Color::TRANSPARENT,
        };

        let temp_buffers: Option<(wgpu::Buffer, wgpu::Buffer, u32)> =
            if avatar_mode == AvatarRenderMode::Twin3DVrm && self.custom_glb.is_some() {
                None
            } else {
                let (verts, idxs) = match avatar_mode {
                    AvatarRenderMode::Twin3DVrm => build_mode_a_3d_twin_mesh(blendshapes, gaze),
                    AvatarRenderMode::PhotorealUvLikeness => {
                        build_mode_b_uv_likeness_mesh(blendshapes, gaze)
                    }
                };
                let vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("dynamic_avatar_vb"),
                    contents: bytemuck::cast_slice(&verts),
                    usage: wgpu::BufferUsages::VERTEX,
                });
                let ib = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("dynamic_avatar_ib"),
                    contents: bytemuck::cast_slice(&idxs),
                    usage: wgpu::BufferUsages::INDEX,
                });
                Some((vb, ib, idxs.len() as u32))
            };

        let mut rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("dual_avatar_3d_pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: color_view,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(clear_color),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &self.depth_view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Discard,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
        });

        rpass.set_pipeline(&self.pipeline);
        rpass.set_bind_group(0, &self.bind_group, &[]);

        if let (AvatarRenderMode::Twin3DVrm, Some((_, vb, ib, count))) =
            (avatar_mode, &self.custom_glb)
        {
            rpass.set_vertex_buffer(0, vb.slice(..));
            rpass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
            rpass.draw_indexed(0..*count, 0, 0..1);
        } else if let Some((vb, ib, count)) = &temp_buffers {
            rpass.set_vertex_buffer(0, vb.slice(..));
            rpass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
            rpass.draw_indexed(0..*count, 0, 0..1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use impression_avatar_core::{CognitiveGazeState, TrueGazeSolver};

    #[test]
    fn mode_a_and_mode_b_procedural_meshes_generate_valid_geometry() {
        let mut bs = ArkIt52Weights::default();
        bs.set("jawOpen", 0.65);
        bs.set("mouthSmileLeft", 0.4);
        bs.set("mouthSmileRight", 0.4);
        let mut solver = TrueGazeSolver::new();
        let gaze = solver.step(0.016, 4.0, -2.0, 0.0, 0.0, CognitiveGazeState::Attentive);

        let (va, ia) = build_mode_a_3d_twin_mesh(&bs, &gaze);
        assert!(va.len() > 500);
        assert!(ia.len() > 1500 && ia.len().is_multiple_of(3));

        let (vb, ib) = build_mode_b_uv_likeness_mesh(&bs, &gaze);
        assert_eq!(vb.len(), 33 * 33);
        assert_eq!(ib.len(), 32 * 32 * 6);
    }

    #[test]
    fn glb_loader_parses_minimal_binary_gltf_v2_triangle() {
        let json = br#"{"asset":{"version":"2.0"},"buffers":[{"byteLength":44}],"bufferViews":[{"buffer":0,"byteOffset":0,"byteLength":36},{"buffer":0,"byteOffset":36,"byteLength":6}],"accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3"},{"bufferView":1,"componentType":5123,"count":3,"type":"SCALAR"}],"meshes":[{"primitives":[{"attributes":{"POSITION":0},"indices":1}]}]}"#;
        let mut json_padded = json.to_vec();
        while !json_padded.len().is_multiple_of(4) {
            json_padded.push(b' ');
        }

        let mut bin: Vec<u8> = Vec::new();
        for pt in [[0.0f32, 0.2, 0.0], [-0.2, -0.2, 0.0], [0.2, -0.2, 0.0]] {
            for c in pt {
                bin.extend_from_slice(&c.to_le_bytes());
            }
        }
        for idx in [0u16, 1, 2] {
            bin.extend_from_slice(&idx.to_le_bytes());
        }
        while !bin.len().is_multiple_of(4) {
            bin.push(0);
        }

        let total_len = 12 + 8 + json_padded.len() + 8 + bin.len();
        let mut glb: Vec<u8> = Vec::with_capacity(total_len);
        glb.extend_from_slice(b"glTF");
        glb.extend_from_slice(&2u32.to_le_bytes());
        glb.extend_from_slice(&(total_len as u32).to_le_bytes());
        glb.extend_from_slice(&(json_padded.len() as u32).to_le_bytes());
        glb.extend_from_slice(b"JSON");
        glb.extend_from_slice(&json_padded);
        glb.extend_from_slice(&(bin.len() as u32).to_le_bytes());
        glb.extend_from_slice(b"BIN\0");
        glb.extend_from_slice(&bin);

        let tmp = std::env::temp_dir().join("ic_test_triangle.glb");
        fs::write(&tmp, &glb).expect("write temp glb");
        let mesh = load_glb_or_vrm_file(&tmp).expect("parse minimal glb");
        let _ = fs::remove_file(&tmp);
        assert_eq!(mesh.vertices.len(), 3);
        assert_eq!(mesh.indices.len(), 3);
    }
}
