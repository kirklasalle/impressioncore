//! Core 3D math, PBR material/submesh structures, texture cache assets, and CC0 character config
//! adapted from Kirk LaSalle's OpenAvatarStudio (MIT OR Apache-2.0) for ImpressionCore Native.

use std::io::Cursor;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use bytemuck::{Pod, Zeroable};

static NEXT_TEXTURE_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vec3 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

#[allow(clippy::should_implement_trait)]
impl Vec3 {
    pub const ZERO: Self = Self {
        x: 0.0,
        y: 0.0,
        z: 0.0,
    };

    #[inline]
    pub const fn new(x: f32, y: f32, z: f32) -> Self {
        Self { x, y, z }
    }

    #[inline]
    pub fn add(self, rhs: Self) -> Self {
        Self::new(self.x + rhs.x, self.y + rhs.y, self.z + rhs.z)
    }

    #[inline]
    pub fn sub(self, rhs: Self) -> Self {
        Self::new(self.x - rhs.x, self.y - rhs.y, self.z - rhs.z)
    }

    #[inline]
    pub fn scale(self, s: f32) -> Self {
        Self::new(self.x * s, self.y * s, self.z * s)
    }

    #[inline]
    pub fn dot(self, rhs: Self) -> f32 {
        self.x * rhs.x + self.y * rhs.y + self.z * rhs.z
    }

    #[inline]
    pub fn cross(self, rhs: Self) -> Self {
        Self::new(
            self.y * rhs.z - self.z * rhs.y,
            self.z * rhs.x - self.x * rhs.z,
            self.x * rhs.y - self.y * rhs.x,
        )
    }

    #[inline]
    pub fn len(self) -> f32 {
        self.dot(self).sqrt()
    }

    #[inline]
    pub fn normalize(self) -> Self {
        let l = self.len();
        if l > 1e-6 && l.is_finite() {
            self.scale(1.0 / l)
        } else {
            Self::new(0.0, 0.0, 1.0)
        }
    }

    #[inline]
    pub fn rotate_x(self, rad: f32) -> Self {
        let (s, c) = rad.sin_cos();
        Self::new(self.x, self.y * c - self.z * s, self.y * s + self.z * c)
    }

    #[inline]
    pub fn rotate_y(self, rad: f32) -> Self {
        let (s, c) = rad.sin_cos();
        Self::new(self.x * c + self.z * s, self.y, -self.x * s + self.z * c)
    }

    #[inline]
    pub fn rotate_z(self, rad: f32) -> Self {
        let (s, c) = rad.sin_cos();
        Self::new(self.x * c - self.y * s, self.x * s + self.y * c, self.z)
    }
}

/// Column-major 4x4 matrix `[f32; 16]`.
#[derive(Clone, Copy, Debug)]
pub struct Mat4(pub [f32; 16]);

#[allow(clippy::should_implement_trait)]
impl Mat4 {
    pub const IDENTITY: Self = Self([
        1.0, 0.0, 0.0, 0.0, //
        0.0, 1.0, 0.0, 0.0, //
        0.0, 0.0, 1.0, 0.0, //
        0.0, 0.0, 0.0, 1.0,
    ]);

    pub fn from_translation(t: Vec3) -> Self {
        Self([
            1.0, 0.0, 0.0, 0.0, //
            0.0, 1.0, 0.0, 0.0, //
            0.0, 0.0, 1.0, 0.0, //
            t.x, t.y, t.z, 1.0,
        ])
    }

    pub fn from_uniform_scale(s: f32) -> Self {
        Self([
            s, 0.0, 0.0, 0.0, //
            0.0, s, 0.0, 0.0, //
            0.0, 0.0, s, 0.0, //
            0.0, 0.0, 0.0, 1.0,
        ])
    }

    pub fn from_mat3_and_translation(m: [f32; 9], t: Vec3) -> Self {
        // `m` is row-major 3x3; store column-major
        Self([
            m[0], m[3], m[6], 0.0, //
            m[1], m[4], m[7], 0.0, //
            m[2], m[5], m[8], 0.0, //
            t.x, t.y, t.z, 1.0,
        ])
    }

    pub fn mul(self, rhs: Self) -> Self {
        let a = self.0;
        let b = rhs.0;
        let mut r = [0.0f32; 16];
        for c in 0..4 {
            for row in 0..4 {
                let mut sum = 0.0f32;
                for k in 0..4 {
                    sum += a[k * 4 + row] * b[c * 4 + k];
                }
                r[c * 4 + row] = sum;
            }
        }
        Self(r)
    }

    pub fn rotate_around_pivot(pivot: Vec3, r_mat: [f32; 9]) -> Self {
        let t1 = Self::from_translation(pivot.scale(-1.0));
        let rot = Self::from_mat3_and_translation(r_mat, Vec3::ZERO);
        let t2 = Self::from_translation(pivot);
        t2.mul(rot).mul(t1)
    }

    #[inline]
    pub fn transform_point(self, p: Vec3) -> Vec3 {
        let m = self.0;
        Vec3::new(
            m[0] * p.x + m[4] * p.y + m[8] * p.z + m[12],
            m[1] * p.x + m[5] * p.y + m[9] * p.z + m[13],
            m[2] * p.x + m[6] * p.y + m[10] * p.z + m[14],
        )
    }

    #[inline]
    pub fn transform_vector(self, v: Vec3) -> Vec3 {
        let m = self.0;
        Vec3::new(
            m[0] * v.x + m[4] * v.y + m[8] * v.z,
            m[1] * v.x + m[5] * v.y + m[9] * v.z,
            m[2] * v.x + m[6] * v.y + m[10] * v.z,
        )
    }

    pub fn look_at_rh(eye: [f32; 3], target: [f32; 3], up: [f32; 3]) -> Self {
        let e = Vec3::new(eye[0], eye[1], eye[2]);
        let t = Vec3::new(target[0], target[1], target[2]);
        let u_up = Vec3::new(up[0], up[1], up[2]);
        let f = t.sub(e).normalize();
        let s = f.cross(u_up).normalize();
        let u = s.cross(f);
        Self([
            s.x,
            u.x,
            -f.x,
            0.0,
            s.y,
            u.y,
            -f.y,
            0.0,
            s.z,
            u.z,
            -f.z,
            0.0,
            -s.dot(e),
            -u.dot(e),
            f.dot(e),
            1.0,
        ])
    }

    pub fn perspective_wgpu(fov_y_rad: f32, aspect: f32, near: f32, far: f32) -> Self {
        let f = 1.0 / (fov_y_rad * 0.5).tan().max(1e-4);
        let nf = 1.0 / (near - far);
        Self([
            f / aspect.max(0.05),
            0.0,
            0.0,
            0.0,
            0.0,
            f,
            0.0,
            0.0,
            0.0,
            0.0,
            far * nf,
            -1.0,
            0.0,
            0.0,
            far * near * nf,
            0.0,
        ])
    }

    pub fn to_cols_2d(self) -> [[f32; 4]; 4] {
        let m = self.0;
        [
            [m[0], m[1], m[2], m[3]],
            [m[4], m[5], m[6], m[7]],
            [m[8], m[9], m[10], m[11]],
            [m[12], m[13], m[14], m[15]],
        ]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MaterialKind {
    Skin = 0,
    EyeInner = 1,
    EyeCornea = 2,
    Teeth = 4,
    GumsTongue = 5,
    HairCard = 6,
    StandardPbr = 7,
    TexturedHair = 9,
    Cloth = 10,
    PhotorealCard = 11,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AlphaMode {
    Opaque,
    AlphaCutout,
    AlphaBlend,
}

#[derive(Debug, Clone)]
pub struct TextureAsset {
    pub id: u64,
    pub width: u32,
    pub height: u32,
    pub srgb: bool,
    pub pixels: Arc<Vec<u8>>,
}

impl TextureAsset {
    pub fn new(width: u32, height: u32, srgb: bool, pixels: Vec<u8>) -> Self {
        let id = NEXT_TEXTURE_ID.fetch_add(1, Ordering::Relaxed);
        Self {
            id,
            width,
            height,
            srgb,
            pixels: Arc::new(pixels),
        }
    }

    pub fn load_from_path(path: &Path, max_dim: u32, srgb: bool) -> Option<Self> {
        if !path.is_file() {
            return None;
        }
        let mut reader = image::ImageReader::open(path).ok()?;
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(8192);
        limits.max_image_height = Some(8192);
        limits.max_alloc = Some(256 * 1024 * 1024);
        reader.limits(limits);
        let img = reader.decode().ok()?;
        let img = if img.width() > max_dim || img.height() > max_dim {
            img.resize(max_dim, max_dim, image::imageops::FilterType::Triangle)
        } else {
            img
        };
        let rgba = img.into_rgba8();
        let (w, h) = rgba.dimensions();
        Some(Self::new(w, h, srgb, rgba.into_raw()))
    }

    pub fn decode_from_memory(bytes: &[u8], max_dim: u32, srgb: bool) -> Option<Self> {
        let mut reader = image::ImageReader::new(Cursor::new(bytes))
            .with_guessed_format()
            .ok()?;
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(8192);
        limits.max_image_height = Some(8192);
        limits.max_alloc = Some(256 * 1024 * 1024);
        reader.limits(limits);
        let img = reader.decode().ok()?;
        let img = if img.width() > max_dim || img.height() > max_dim {
            img.resize(max_dim, max_dim, image::imageops::FilterType::Triangle)
        } else {
            img
        };
        let rgba = img.into_rgba8();
        let (w, h) = rgba.dimensions();
        Some(Self::new(w, h, srgb, rgba.into_raw()))
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct PbrVertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
    pub tangent: [f32; 4],
    pub color: [f32; 4],
}

impl PbrVertex {
    const ATTRIBS: [wgpu::VertexAttribute; 5] = wgpu::vertex_attr_array![
        0 => Float32x3,
        1 => Float32x3,
        2 => Float32x2,
        3 => Float32x4,
        4 => Float32x4,
    ];

    pub fn layout() -> wgpu::VertexBufferLayout<'static> {
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<PbrVertex>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &Self::ATTRIBS,
        }
    }
}

/// Maximum number of 4x4 bone matrices bound in the WGSL skinning storage buffer.
pub const MAX_SKIN_BONES: usize = 256;

/// Static rest-pose skinned vertex uploaded once per CC0 character configuration.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct SkinnedPbrVertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
    pub tangent: [f32; 4],
    pub color: [f32; 4],
    pub joints: [u32; 4],
    pub weights: [f32; 4],
}

impl SkinnedPbrVertex {
    const ATTRIBS: [wgpu::VertexAttribute; 7] = wgpu::vertex_attr_array![
        0 => Float32x3,
        1 => Float32x3,
        2 => Float32x2,
        3 => Float32x4,
        4 => Float32x4,
        5 => Uint32x4,
        6 => Float32x4,
    ];

    pub fn layout() -> wgpu::VertexBufferLayout<'static> {
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<SkinnedPbrVertex>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &Self::ATTRIBS,
        }
    }
}

#[derive(Debug, Clone)]
pub struct GpuSkinnedSubMesh {
    pub name: String,
    pub vertices: Vec<SkinnedPbrVertex>,
    pub indices: Vec<u32>,
    pub material: MaterialKind,
    pub base_color_rgb: [u8; 3],
    pub uses_hair_tint: bool,
    pub roughness: f32,
    pub metallic: f32,
    pub alpha_mode: AlphaMode,
    pub double_sided: bool,
    pub is_scanned_asset: bool,
    pub custom_albedo: Option<TextureAsset>,
    pub custom_normal: Option<TextureAsset>,
}

#[derive(Debug, Clone)]
pub struct GpuSkinningFrame {
    pub bone_matrices: Vec<[[f32; 4]; 4]>,
    pub eye_centers: [Vec3; 2],
    pub eye_radius: f32,
    pub blink_m: f32,
    pub mouth_open: f32,
}

#[derive(Debug, Clone)]
pub struct MorphTargetDeltas {
    pub ark_index: usize,
    pub deltas: Vec<(u32, Vec3)>,
}

#[derive(Debug, Clone)]
pub struct PbrSubMesh {
    pub name: String,
    pub positions: Vec<Vec3>,
    pub normals: Vec<Vec3>,
    pub uvs: Vec<[f32; 2]>,
    pub tangents: Vec<[f32; 4]>,
    pub colors: Vec<[f32; 4]>,
    pub indices: Vec<[u32; 3]>,
    pub material: MaterialKind,
    pub base_color_rgb: [u8; 3],
    pub roughness: f32,
    pub metallic: f32,
    pub alpha_mode: AlphaMode,
    pub double_sided: bool,
    pub is_scanned_asset: bool,
    pub custom_albedo: Option<TextureAsset>,
    pub custom_normal: Option<TextureAsset>,
    pub morph_targets: Vec<MorphTargetDeltas>,
}

impl PbrSubMesh {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        name: &str,
        material: MaterialKind,
        base_color_rgb: [u8; 3],
        roughness: f32,
        metallic: f32,
        alpha_mode: AlphaMode,
        double_sided: bool,
    ) -> Self {
        Self {
            name: name.to_string(),
            positions: Vec::new(),
            normals: Vec::new(),
            uvs: Vec::new(),
            tangents: Vec::new(),
            colors: Vec::new(),
            indices: Vec::new(),
            material,
            base_color_rgb,
            roughness,
            metallic,
            alpha_mode,
            double_sided,
            is_scanned_asset: false,
            custom_albedo: None,
            custom_normal: None,
            morph_targets: Vec::new(),
        }
    }

    pub fn recompute_normals(&mut self) {
        let count = self.positions.len();
        self.normals.resize(count, Vec3::ZERO);
        self.normals.fill(Vec3::ZERO);
        for tri in &self.indices {
            let (ia, ib, ic) = (tri[0] as usize, tri[1] as usize, tri[2] as usize);
            if ia >= count || ib >= count || ic >= count {
                continue;
            }
            let a = self.positions[ia];
            let b = self.positions[ib];
            let c = self.positions[ic];
            let wn = b.sub(a).cross(c.sub(a));
            self.normals[ia] = self.normals[ia].add(wn);
            self.normals[ib] = self.normals[ib].add(wn);
            self.normals[ic] = self.normals[ic].add(wn);
        }
        for n in &mut self.normals {
            *n = n.normalize();
        }
    }

    pub fn recompute_tangents(&mut self) {
        let count = self.positions.len();
        self.tangents.resize(count, [1.0, 0.0, 0.0, 1.0]);
        let mut tan1 = vec![Vec3::ZERO; count];
        for tri in &self.indices {
            let (i0, i1, i2) = (tri[0] as usize, tri[1] as usize, tri[2] as usize);
            if i0 >= count || i1 >= count || i2 >= count {
                continue;
            }
            let p0 = self.positions[i0];
            let p1 = self.positions[i1];
            let p2 = self.positions[i2];
            let uv0 = self.uvs.get(i0).copied().unwrap_or([0.0, 0.0]);
            let uv1 = self.uvs.get(i1).copied().unwrap_or([1.0, 0.0]);
            let uv2 = self.uvs.get(i2).copied().unwrap_or([0.0, 1.0]);
            let e1 = p1.sub(p0);
            let e2 = p2.sub(p0);
            let du1 = uv1[0] - uv0[0];
            let dv1 = uv1[1] - uv0[1];
            let du2 = uv2[0] - uv0[0];
            let dv2 = uv2[1] - uv0[1];
            let det = du1 * dv2 - du2 * dv1;
            if det.abs() > 1e-7 {
                let r = 1.0 / det;
                let sdir = e1.scale(dv2 * r).sub(e2.scale(dv1 * r));
                tan1[i0] = tan1[i0].add(sdir);
                tan1[i1] = tan1[i1].add(sdir);
                tan1[i2] = tan1[i2].add(sdir);
            }
        }
        for i in 0..count {
            let n = self.normals.get(i).copied().unwrap_or(Vec3::new(0.0, 0.0, 1.0));
            let t = tan1[i];
            let ortho = t.sub(n.scale(n.dot(t)));
            let tn = if ortho.dot(ortho) > 1e-8 {
                ortho.normalize()
            } else if n.y.abs() < 0.9 {
                Vec3::new(0.0, 1.0, 0.0).cross(n).normalize()
            } else {
                Vec3::new(1.0, 0.0, 0.0).cross(n).normalize()
            };
            self.tangents[i] = [tn.x, tn.y, tn.z, 1.0];
        }
    }

    pub fn pack_vertices_and_indices(&self) -> (Vec<PbrVertex>, Vec<u32>) {
        let count = self.positions.len();
        let mut verts = Vec::with_capacity(count);
        for i in 0..count {
            let p = self.positions[i];
            let n = self
                .normals
                .get(i)
                .copied()
                .unwrap_or(Vec3::new(0.0, 0.0, 1.0));
            let uv = self.uvs.get(i).copied().unwrap_or([0.5, 0.5]);
            let t = self
                .tangents
                .get(i)
                .copied()
                .unwrap_or([1.0, 0.0, 0.0, 1.0]);
            let c = self.colors.get(i).copied().unwrap_or([1.0, 1.0, 1.0, 1.0]);
            verts.push(PbrVertex {
                position: [p.x, p.y, p.z],
                normal: [n.x, n.y, n.z],
                uv,
                tangent: t,
                color: c,
            });
        }
        let mut idxs = Vec::with_capacity(self.indices.len() * 3);
        for tri in &self.indices {
            idxs.extend_from_slice(tri);
        }
        (verts, idxs)
    }
}

#[derive(Debug, Clone)]
pub struct PbrScene {
    pub submeshes: Vec<PbrSubMesh>,
    pub eye_centers: [Vec3; 2],
    pub eye_radius: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cc0SkinStyle {
    Male,
    Female,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cc0HairStyle {
    ShortCrop,
    SidePart,
    LongBob,
    Afro,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cc0EyeColor {
    Blue,
    Green,
    Brown,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Cc0CharacterConfig {
    pub skin_style: Cc0SkinStyle,
    pub hair_style: Cc0HairStyle,
    pub eye_color: Cc0EyeColor,
    pub hair_rgb: [u8; 3],
    pub blush: f32,
    pub full_body: bool,
}

impl Default for Cc0CharacterConfig {
    fn default() -> Self {
        Self {
            skin_style: Cc0SkinStyle::Male,
            hair_style: Cc0HairStyle::ShortCrop,
            eye_color: Cc0EyeColor::Blue,
            hair_rgb: [58, 42, 32],
            blush: 0.16,
            full_body: false,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct CameraOrbit {
    pub yaw_deg: f32,
    pub pitch_deg: f32,
    pub distance: f32,
    pub target_y: f32,
}

impl Default for CameraOrbit {
    fn default() -> Self {
        Self {
            yaw_deg: 0.0,
            pitch_deg: 2.0,
            distance: 5.90,
            target_y: 0.10,
        }
    }
}

#[inline]
pub fn srgb_u8_to_linear(v: u8) -> f32 {
    let s = (v as f32) / 255.0;
    if s <= 0.04045 {
        s / 12.92
    } else {
        ((s + 0.055) / 1.055).powf(2.4)
    }
}
