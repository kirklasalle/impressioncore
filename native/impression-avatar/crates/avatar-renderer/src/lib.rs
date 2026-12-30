//! ImpressionCore 60 FPS Cinema PBR `wgpu` Dual-Avatar Renderer (GTX 1050 Ti Pascal `sm_61`)
//! - Mode A (`Twin3DVrm`): OpenAvatarStudio CC0 163-Bone + 60-FACS Skeletal Human PBR+SSS
//!   (scanned skin, two-layer refracted eyes + wet cornea catchlights, teeth, tongue, brows,
//!   lashes, hair, shirt) + multi-primitive textured 52-ARKit `.glb` / `.vrm` importer.
//! - Mode B (`PhotorealUvLikeness`): 60+ FPS Multi-Expression Photoreal Studio Personas
//!   (`Marcus`, `KristaNexus` 12-state bank, `Elena`) + 1-click Live Kinect/UVC Official Virtual ID!
//! - Supports both Desktop Studio backdrop and `F11` Premultiplied-Alpha DWM Transparent Overlay.

pub mod cc0_rig;
pub mod gltf_pbr;
pub mod photoreal_persona;
pub mod types;

use std::collections::HashMap;
use std::f32::consts::PI;
use std::path::Path;
use std::time::Instant;

use bytemuck::{Pod, Zeroable};
use impression_avatar_core::{
    ArkIt52Weights, AvatarRenderMode, GazeKinematicsStep, WindowDisplayMode,
};
use wgpu::util::DeviceExt;

pub use cc0_rig::{discover_cc0_human_dir, Cc0HumanRig};
pub use gltf_pbr::{discover_glb_files, load_gltf_avatar_from_path, ImportedGltfAvatar};
pub use photoreal_persona::{
    discover_studio_personas, PersonaEntry, PhotorealFrameDrive, PhotorealPersonaRig,
};
pub use types::{
    AlphaMode, CameraOrbit, Cc0CharacterConfig, Cc0EyeColor, Cc0HairStyle, Cc0SkinStyle,
    GpuSkinnedSubMesh, GpuSkinningFrame, Mat4, MaterialKind, PbrScene, PbrSubMesh, PbrVertex,
    SkinnedPbrVertex, TextureAsset, Vec3, MAX_SKIN_BONES,
};

pub fn save_rgba_png(path: &Path, width: u32, height: u32, rgba: &[u8]) -> Result<(), String> {
    let img = image::RgbaImage::from_raw(width, height, rgba.to_vec())
        .ok_or_else(|| "Invalid RGBA buffer dimensions for PNG export".to_string())?;
    img.save(path)
        .map_err(|e| format!("Failed saving PNG '{}': {e}", path.display()))
}

const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth24Plus;
const PBR_WGSL: &str = include_str!("pbr_shader.wgsl");

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct GlobalUniforms {
    view_proj: [[f32; 4]; 4],
    cam_pos: [f32; 4],
    key_dir_int: [f32; 4],
    key_color: [f32; 4],
    rim_dir_int: [f32; 4],
    rim_color: [f32; 4],
    bg_color: [f32; 4],
    eye_left: [f32; 4],
    eye_right: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct MaterialUniforms {
    base_color: [f32; 4],
    params: [f32; 4],
}

struct CachedGpuTexture {
    _tex: wgpu::Texture,
    view: wgpu::TextureView,
}

struct SubMeshGpuSlot {
    vb: wgpu::Buffer,
    vb_cap_bytes: u64,
    vb_used_bytes: u64,
    ib: wgpu::Buffer,
    ib_cap_bytes: u64,
    ib_used_bytes: u64,
    mat_buf: wgpu::Buffer,
    mat_bg: wgpu::BindGroup,
    albedo_tex_id: Option<u64>,
    normal_tex_id: Option<u64>,
    index_count: u32,
    alpha_mode: AlphaMode,
    double_sided: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Cc0GeometryKey {
    skin_style: Cc0SkinStyle,
    hair_style: Cc0HairStyle,
    eye_color: Cc0EyeColor,
    full_body: bool,
}

impl Cc0GeometryKey {
    fn from_cfg(cfg: &Cc0CharacterConfig) -> Self {
        Self {
            skin_style: cfg.skin_style,
            hair_style: cfg.hair_style,
            eye_color: cfg.eye_color,
            full_body: cfg.full_body,
        }
    }
}

struct GpuSkinnedSlot {
    vb: wgpu::Buffer,
    vb_bytes: u64,
    ib: wgpu::Buffer,
    ib_bytes: u64,
    mat_buf: wgpu::Buffer,
    mat_bg: wgpu::BindGroup,
    index_count: u32,
    material: MaterialKind,
    base_color_rgb: [u8; 3],
    uses_hair_tint: bool,
    roughness: f32,
    metallic: f32,
    alpha_mode: AlphaMode,
    double_sided: bool,
    is_scanned_asset: bool,
}

enum ActiveDrawSource {
    SubMeshes(usize),
    SkinnedCc0,
    PersonaQuad,
    None,
}

pub struct DualAvatarWgpuRenderer {
    backdrop_pipeline: wgpu::RenderPipeline,
    opaque_single_pipeline: wgpu::RenderPipeline,
    opaque_double_pipeline: wgpu::RenderPipeline,
    blend_single_pipeline: wgpu::RenderPipeline,
    blend_double_pipeline: wgpu::RenderPipeline,
    skinned_opaque_single_pipeline: wgpu::RenderPipeline,
    skinned_opaque_double_pipeline: wgpu::RenderPipeline,
    skinned_blend_single_pipeline: wgpu::RenderPipeline,
    skinned_blend_double_pipeline: wgpu::RenderPipeline,
    global_buf: wgpu::Buffer,
    bone_buf: wgpu::Buffer,
    global_bg: wgpu::BindGroup,
    _hdri_tex: CachedGpuTexture,
    _brdf_tex: CachedGpuTexture,
    _hdri_sampler: wgpu::Sampler,
    mat_bgl: wgpu::BindGroupLayout,
    mat_sampler: wgpu::Sampler,
    white_srgb: CachedGpuTexture,
    flat_normal: CachedGpuTexture,
    tex_cache: HashMap<u64, CachedGpuTexture>,
    submesh_slots: Vec<SubMeshGpuSlot>,
    cc0_gpu_cache: Option<(Cc0GeometryKey, Vec<GpuSkinnedSlot>)>,
    persona_gpu_tex: Option<(u32, u32, wgpu::Texture, wgpu::TextureView)>,
    persona_tex_gen: u64,
    persona_quad_slot: Option<(u64, SubMeshGpuSlot)>,
    _depth_tex: wgpu::Texture,
    depth_view: wgpu::TextureView,
    depth_size: (u32, u32),
    surface_is_srgb: bool,
    boot_instant: Instant,
    pub cc0_rig: Option<Cc0HumanRig>,
    pub cc0_config: Cc0CharacterConfig,
    pub camera_orbit: CameraOrbit,
    custom_gltf: Option<ImportedGltfAvatar>,
    pub personas: Vec<PersonaEntry>,
    pub active_persona_idx: Option<usize>,
    pub active_persona_rig: PhotorealPersonaRig,
}

fn generate_studio_hdri_rgba8(w: u32, h: u32) -> Vec<u8> {
    let mut out = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        let v = (y as f32 + 0.5) / (h as f32);
        let theta = (0.5 - v) * PI;
        let dir_y = theta.sin();
        let cos_t = theta.cos();
        for x in 0..w {
            let u = (x as f32 + 0.5) / (w as f32);
            let phi = (u - 0.5) * 2.0 * PI;
            let dir = Vec3::new(phi.sin() * cos_t, dir_y, phi.cos() * cos_t).normalize();

            // Warm key softbox + cool cyan-slate fill + ground bounce (strictly zero purple/violet)
            let sky_t = (dir.y * 0.5 + 0.5).clamp(0.0, 1.0);
            let mut r = 0.08 + 0.22 * sky_t;
            let mut g = 0.10 + 0.25 * sky_t;
            let mut b = 0.13 + 0.29 * sky_t;

            let key_box = dir.dot(Vec3::new(0.45, 0.42, 0.78).normalize()).max(0.0).powf(7.0);
            let fill_box = dir.dot(Vec3::new(-0.62, 0.24, 0.74).normalize()).max(0.0).powf(5.0);
            r += key_box * 0.85 + fill_box * 0.22;
            g += key_box * 0.80 + fill_box * 0.28;
            b += key_box * 0.74 + fill_box * 0.34;

            let idx = ((y * w + x) * 4) as usize;
            out[idx] = (r.clamp(0.0, 1.0) * 255.0) as u8;
            out[idx + 1] = (g.clamp(0.0, 1.0) * 255.0) as u8;
            out[idx + 2] = (b.clamp(0.0, 1.0) * 255.0) as u8;
            out[idx + 3] = 255;
        }
    }
    out
}

fn generate_brdf_lut_rgba8(size: u32) -> Vec<u8> {
    let mut out = vec![0u8; (size * size * 4) as usize];
    for y in 0..size {
        let rough = ((y as f32 + 0.5) / (size as f32)).clamp(0.02, 1.0);
        for x in 0..size {
            let ndotv = ((x as f32 + 0.5) / (size as f32)).clamp(0.02, 1.0);
            // Karis analytical split-sum BRDF approximation
            let c0 = [-1.0f32, -0.0275, -0.572, 0.022];
            let c1 = [1.0f32, 0.0425, 1.04, -0.04];
            let r = [
                rough * c0[0] + c1[0],
                rough * c0[1] + c1[1],
                rough * c0[2] + c1[2],
                rough * c0[3] + c1[3],
            ];
            let a004 = (r[0] * r[0]).min((-9.28 * ndotv).exp2()) * r[0] + r[1];
            let scale = (-1.04 * a004 + r[2]).clamp(0.0, 1.0);
            let bias = (1.04 * a004 + r[3]).clamp(0.0, 1.0);
            let idx = ((y * size + x) * 4) as usize;
            out[idx] = (scale * 255.0) as u8;
            out[idx + 1] = (bias * 255.0) as u8;
            out[idx + 2] = 0;
            out[idx + 3] = 255;
        }
    }
    out
}

fn build_fallback_sculpted_bust(bs: &ArkIt52Weights, gaze: &GazeKinematicsStep) -> PbrScene {
    let mut head = PbrSubMesh::new(
        "FallbackSculptedHead",
        MaterialKind::Skin,
        [218, 174, 148],
        0.44,
        0.0,
        AlphaMode::Opaque,
        false,
    );
    let jaw_open = bs.get("jawOpen");
    let rings = 28u32;
    let segs = 36u32;
    for r in 0..=rings {
        let v = (r as f32) / (rings as f32);
        let phi = v * PI;
        let (sp, cp) = phi.sin_cos();
        for s in 0..=segs {
            let u = (s as f32) / (segs as f32);
            let theta = (u - 0.5) * 2.0 * PI;
            let (st, ct) = theta.sin_cos();
            let mut x = 0.52 * sp * st;
            let mut y = 0.68 * cp + 0.06;
            let z = 0.56 * sp * ct;
            if y < -0.10 && z > 0.0 {
                let chin_t = ((-0.10 - y) / 0.55).clamp(0.0, 1.0);
                x *= 1.0 - 0.24 * chin_t;
                y -= jaw_open * 0.14 * chin_t;
            }
            head.positions.push(Vec3::new(x, y, z));
            head.uvs.push([u, v]);
            head.colors.push([0.0, 1.0, 0.35, 1.0]);
        }
    }
    let row = segs + 1;
    for r in 0..rings {
        for s in 0..segs {
            let i0 = r * row + s;
            let i1 = i0 + 1;
            let i2 = (r + 1) * row + s;
            let i3 = i2 + 1;
            head.indices.push([i0, i2, i1]);
            head.indices.push([i1, i2, i3]);
        }
    }
    head.recompute_normals();
    head.recompute_tangents();
    let _ = gaze;
    PbrScene {
        submeshes: vec![head],
        eye_centers: [Vec3::new(-0.22, 0.14, 0.48), Vec3::new(0.22, 0.14, 0.48)],
        eye_radius: 0.095,
    }
}

impl DualAvatarWgpuRenderer {
    fn upload_rgba_tex(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        label: &str,
        width: u32,
        height: u32,
        srgb: bool,
        pixels: &[u8],
    ) -> CachedGpuTexture {
        let format = if srgb {
            wgpu::TextureFormat::Rgba8UnormSrgb
        } else {
            wgpu::TextureFormat::Rgba8Unorm
        };
        let tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width: width.max(1),
                height: height.max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            pixels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width.max(1) * 4),
                rows_per_image: Some(height.max(1)),
            },
            wgpu::Extent3d {
                width: width.max(1),
                height: height.max(1),
                depth_or_array_layers: 1,
            },
        );
        let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
        CachedGpuTexture { _tex: tex, view }
    }

    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        surface_format: wgpu::TextureFormat,
        width: u32,
        height: u32,
    ) -> Self {
        let fallback_root = std::env::var("IMPRESSIONCORE_PROJECT_ROOT")
            .map(std::path::PathBuf::from)
            .ok()
            .filter(|p| p.is_dir())
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| std::path::PathBuf::from("."));
        Self::new_with_repo_root(
            device,
            queue,
            surface_format,
            width,
            height,
            &fallback_root,
        )
    }

    pub fn new_with_repo_root(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        surface_format: wgpu::TextureFormat,
        width: u32,
        height: u32,
        repo_root: &Path,
    ) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("impressioncore_pbr_avatar_wgsl"),
            source: wgpu::ShaderSource::Wgsl(PBR_WGSL.into()),
        });

        let global_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pbr_global_bgl"),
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
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });

        let mat_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pbr_mat_bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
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
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let global_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("pbr_global_ubo"),
            contents: bytemuck::bytes_of(&GlobalUniforms::zeroed()),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let init_bones = vec![Mat4::IDENTITY.to_cols_2d(); MAX_SKIN_BONES];
        let bone_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("pbr_skin_bones_ssbo"),
            contents: bytemuck::cast_slice(&init_bones),
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        });

        let hdri_tex = Self::upload_rgba_tex(
            device,
            queue,
            "studio_hdri",
            128,
            64,
            false,
            &generate_studio_hdri_rgba8(128, 64),
        );
        let brdf_tex = Self::upload_rgba_tex(
            device,
            queue,
            "brdf_lut",
            64,
            64,
            false,
            &generate_brdf_lut_rgba8(64),
        );
        let hdri_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("hdri_sampler"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let mat_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("mat_sampler"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        let global_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pbr_global_bg"),
            layout: &global_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: global_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&hdri_tex.view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&hdri_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&brdf_tex.view),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: bone_buf.as_entire_binding(),
                },
            ],
        });

        let backdrop_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("backdrop_layout"),
            bind_group_layouts: &[&global_bgl],
            push_constant_ranges: &[],
        });
        let backdrop_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("backdrop_pipeline"),
            layout: Some(&backdrop_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_backdrop"),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_backdrop"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: surface_format,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: false,
                depth_compare: wgpu::CompareFunction::Always,
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        let mesh_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("pbr_mesh_layout"),
            bind_group_layouts: &[&global_bgl, &mat_bgl],
            push_constant_ranges: &[],
        });

        let make_mesh_pipeline = |label: &str,
                                  vs_entry: &str,
                                  v_layout: wgpu::VertexBufferLayout<'static>,
                                  cull: Option<wgpu::Face>,
                                  depth_write: bool| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&mesh_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some(vs_entry),
                    buffers: &[v_layout],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_main"),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: surface_format,
                        blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    cull_mode: cull,
                    front_face: wgpu::FrontFace::Ccw,
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH_FORMAT,
                    depth_write_enabled: depth_write,
                    depth_compare: wgpu::CompareFunction::LessEqual,
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: wgpu::MultisampleState::default(),
                multiview: None,
                cache: None,
            })
        };

        let opaque_single_pipeline = make_mesh_pipeline(
            "pbr_opaque_single",
            "vs_main",
            PbrVertex::layout(),
            Some(wgpu::Face::Back),
            true,
        );
        let opaque_double_pipeline = make_mesh_pipeline(
            "pbr_opaque_double",
            "vs_main",
            PbrVertex::layout(),
            None,
            true,
        );
        let blend_single_pipeline = make_mesh_pipeline(
            "pbr_blend_single",
            "vs_main",
            PbrVertex::layout(),
            Some(wgpu::Face::Back),
            false,
        );
        let blend_double_pipeline = make_mesh_pipeline(
            "pbr_blend_double",
            "vs_main",
            PbrVertex::layout(),
            None,
            false,
        );
        let skinned_opaque_single_pipeline = make_mesh_pipeline(
            "pbr_skinned_opaque_single",
            "vs_skinned",
            SkinnedPbrVertex::layout(),
            Some(wgpu::Face::Back),
            true,
        );
        let skinned_opaque_double_pipeline = make_mesh_pipeline(
            "pbr_skinned_opaque_double",
            "vs_skinned",
            SkinnedPbrVertex::layout(),
            None,
            true,
        );
        let skinned_blend_single_pipeline = make_mesh_pipeline(
            "pbr_skinned_blend_single",
            "vs_skinned",
            SkinnedPbrVertex::layout(),
            Some(wgpu::Face::Back),
            false,
        );
        let skinned_blend_double_pipeline = make_mesh_pipeline(
            "pbr_skinned_blend_double",
            "vs_skinned",
            SkinnedPbrVertex::layout(),
            None,
            false,
        );

        let white_srgb =
            Self::upload_rgba_tex(device, queue, "white_1x1", 1, 1, true, &[255, 255, 255, 255]);
        let flat_normal = Self::upload_rgba_tex(
            device,
            queue,
            "flat_normal_1x1",
            1,
            1,
            false,
            &[128, 128, 255, 255],
        );

        let (depth_tex, depth_view, depth_size) = Self::create_depth_view(device, width, height);

        let cc0_rig = discover_cc0_human_dir(repo_root).and_then(|d| Cc0HumanRig::load_from_dir(&d).ok());
        let personas = discover_studio_personas(repo_root);
        let (active_persona_idx, active_persona_rig) = if let Some(first) = personas.first() {
            match PhotorealPersonaRig::from_image_path(&first.path, &first.label) {
                Ok(rig) => (Some(0), rig),
                Err(_) => (None, PhotorealPersonaRig::from_synthetic_studio(256, 256)),
            }
        } else {
            (None, PhotorealPersonaRig::from_synthetic_studio(256, 256))
        };

        Self {
            backdrop_pipeline,
            opaque_single_pipeline,
            opaque_double_pipeline,
            blend_single_pipeline,
            blend_double_pipeline,
            skinned_opaque_single_pipeline,
            skinned_opaque_double_pipeline,
            skinned_blend_single_pipeline,
            skinned_blend_double_pipeline,
            global_buf,
            bone_buf,
            global_bg,
            _hdri_tex: hdri_tex,
            _brdf_tex: brdf_tex,
            _hdri_sampler: hdri_sampler,
            mat_bgl,
            mat_sampler,
            white_srgb,
            flat_normal,
            tex_cache: HashMap::new(),
            submesh_slots: Vec::new(),
            cc0_gpu_cache: None,
            persona_gpu_tex: None,
            persona_tex_gen: 0,
            persona_quad_slot: None,
            _depth_tex: depth_tex,
            depth_view,
            depth_size,
            surface_is_srgb: surface_format.is_srgb(),
            boot_instant: Instant::now(),
            cc0_rig,
            cc0_config: Cc0CharacterConfig::default(),
            camera_orbit: CameraOrbit::default(),
            custom_gltf: None,
            personas,
            active_persona_idx,
            active_persona_rig,
        }
    }

    fn create_depth_view(
        device: &wgpu::Device,
        w: u32,
        h: u32,
    ) -> (wgpu::Texture, wgpu::TextureView, (u32, u32)) {
        let sz = (w.max(1), h.max(1));
        let tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("pbr_avatar_depth"),
            size: wgpu::Extent3d {
                width: sz.0,
                height: sz.1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
        (tex, view, sz)
    }

    pub fn resize(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        let sz = (width.max(1), height.max(1));
        if self.depth_size != sz {
            let (tex, view, actual) = Self::create_depth_view(device, sz.0, sz.1);
            self._depth_tex = tex;
            self.depth_view = view;
            self.depth_size = actual;
        }
    }

    pub fn has_cc0_human_rig(&self) -> bool {
        self.cc0_rig.is_some()
    }

    pub fn load_custom_glb(&mut self, _device: &wgpu::Device, path: &Path) -> Result<String, String> {
        let gltf = load_gltf_avatar_from_path(path)?;
        let summary = format!(
            "{} ({} tris, {} ARKit morphs)",
            gltf.source_name,
            gltf.total_triangles,
            gltf.recognized_morphs.len()
        );
        self.custom_gltf = Some(gltf);
        Ok(summary)
    }

    pub fn clear_custom_glb(&mut self) {
        self.custom_gltf = None;
    }

    pub fn active_glb_name(&self) -> Option<&str> {
        self.custom_gltf.as_ref().map(|g| g.source_name.as_str())
    }

    pub fn select_studio_persona(&mut self, index: usize) -> Result<String, String> {
        let entry = self
            .personas
            .get(index)
            .ok_or_else(|| "Invalid persona index".to_string())?;
        let rig = PhotorealPersonaRig::from_image_path(&entry.path, &entry.label)?;
        let label = rig.label.clone();
        self.active_persona_idx = Some(index);
        self.active_persona_rig = rig;
        Ok(label)
    }

    pub fn upload_likeness_bgra(
        &mut self,
        _queue: &wgpu::Queue,
        bgra: &[u8],
        width: u32,
        height: u32,
        bbox: Option<[i32; 4]>,
    ) -> Result<(), String> {
        let rig = PhotorealPersonaRig::from_bgra_capture(bgra, width, height, bbox)?;
        self.active_persona_idx = None;
        self.active_persona_rig = rig;
        Ok(())
    }

    fn populate_cached_tex(
        tex_cache: &mut HashMap<u64, CachedGpuTexture>,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        asset: &Option<TextureAsset>,
    ) {
        if let Some(tex) = asset {
            tex_cache.entry(tex.id).or_insert_with(|| {
                Self::upload_rgba_tex(
                    device,
                    queue,
                    "cached_avatar_tex",
                    tex.width,
                    tex.height,
                    tex.srgb,
                    &tex.pixels,
                )
            });
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render_avatar_pass(
        &mut self,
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
        let (vw, vh) = self.depth_size;
        let aspect = (vw as f32) / (vh.max(1) as f32);
        let is_overlay = matches!(
            window_mode,
            WindowDisplayMode::TransparentCompanionOverlay
        );
        let time_secs = self.boot_instant.elapsed().as_secs_f32();
        let speech_energy = if speaking {
            (0.25 + blendshapes.get("jawOpen") * 0.75).clamp(0.0, 1.0)
        } else {
            0.0
        };

        // Offset camera target slightly left when Studio 320px left dock is visible so avatar centers in viewport
        let studio_shift_x = if is_overlay { 0.0 } else { -0.28 };
        let orbit_yaw = self.camera_orbit.yaw_deg.to_radians();
        let orbit_pitch = self.camera_orbit.pitch_deg.clamp(-35.0, 35.0).to_radians();
        let dist = if self.cc0_config.full_body && avatar_mode == AvatarRenderMode::Twin3DVrm {
            self.camera_orbit.distance * 1.32
        } else {
            self.camera_orbit.distance
        };
        let target = [studio_shift_x, self.camera_orbit.target_y, 0.0];
        let cam_eye = [
            target[0] + dist * orbit_pitch.cos() * orbit_yaw.sin(),
            target[1] + dist * orbit_pitch.sin(),
            target[2] + dist * orbit_pitch.cos() * orbit_yaw.cos(),
        ];
        let view = Mat4::look_at_rh(cam_eye, target, [0.0, 1.0, 0.0]);
        let proj = Mat4::perspective_wgpu(0.42, aspect, 0.25, 35.0);
        let view_proj = proj.mul(view);

        let mut draw_source = ActiveDrawSource::None;
        let mut eye_l = Vec3::new(-0.22, 0.14, 0.48);
        let mut eye_r = Vec3::new(0.22, 0.14, 0.48);
        let mut eye_rad = 0.095f32;

        match avatar_mode {
            AvatarRenderMode::Twin3DVrm => {
                // Fast Path (NOV-03): GPU WGSL 163-Bone LBS for CC0 Human (0 per-frame vertex rebuilds)
                if self.custom_gltf.is_none() {
                    if let Some(ref cc0) = self.cc0_rig {
                        let geom_key = Cc0GeometryKey::from_cfg(&self.cc0_config);
                        let need_rebuild = match &self.cc0_gpu_cache {
                            Some((k, _)) => *k != geom_key,
                            None => true,
                        };
                        if need_rebuild {
                            let rest_meshes = cc0.build_rest_skinned_meshes(&self.cc0_config);
                            let mut gpu_slots = Vec::with_capacity(rest_meshes.len());
                            for sm in rest_meshes {
                                if sm.indices.is_empty() || sm.vertices.is_empty() {
                                    continue;
                                }
                                let vb_bytes = std::mem::size_of_val(sm.vertices.as_slice()) as u64;
                                let ib_bytes = std::mem::size_of_val(sm.indices.as_slice()) as u64;
                                let vb =
                                    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                                        label: Some("pbr_cc0_skinned_vb"),
                                        contents: bytemuck::cast_slice(&sm.vertices),
                                        usage: wgpu::BufferUsages::VERTEX,
                                    });
                                let ib =
                                    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                                        label: Some("pbr_cc0_skinned_ib"),
                                        contents: bytemuck::cast_slice(&sm.indices),
                                        usage: wgpu::BufferUsages::INDEX,
                                    });
                                let mat_buf =
                                    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                                        label: Some("pbr_cc0_skinned_mat_ubo"),
                                        contents: bytemuck::bytes_of(&MaterialUniforms::zeroed()),
                                        usage: wgpu::BufferUsages::UNIFORM
                                            | wgpu::BufferUsages::COPY_DST,
                                    });
                                Self::populate_cached_tex(
                                    &mut self.tex_cache,
                                    device,
                                    queue,
                                    &sm.custom_albedo,
                                );
                                Self::populate_cached_tex(
                                    &mut self.tex_cache,
                                    device,
                                    queue,
                                    &sm.custom_normal,
                                );
                                let albedo_view = sm
                                    .custom_albedo
                                    .as_ref()
                                    .and_then(|t| self.tex_cache.get(&t.id))
                                    .map(|c| &c.view)
                                    .unwrap_or(&self.white_srgb.view);
                                let normal_view = sm
                                    .custom_normal
                                    .as_ref()
                                    .and_then(|t| self.tex_cache.get(&t.id))
                                    .map(|c| &c.view)
                                    .unwrap_or(&self.flat_normal.view);
                                let mat_bg =
                                    device.create_bind_group(&wgpu::BindGroupDescriptor {
                                        label: Some("pbr_cc0_skinned_mat_bg"),
                                        layout: &self.mat_bgl,
                                        entries: &[
                                            wgpu::BindGroupEntry {
                                                binding: 0,
                                                resource: mat_buf.as_entire_binding(),
                                            },
                                            wgpu::BindGroupEntry {
                                                binding: 1,
                                                resource: wgpu::BindingResource::TextureView(
                                                    albedo_view,
                                                ),
                                            },
                                            wgpu::BindGroupEntry {
                                                binding: 2,
                                                resource: wgpu::BindingResource::TextureView(
                                                    normal_view,
                                                ),
                                            },
                                            wgpu::BindGroupEntry {
                                                binding: 3,
                                                resource: wgpu::BindingResource::Sampler(
                                                    &self.mat_sampler,
                                                ),
                                            },
                                        ],
                                    });
                                gpu_slots.push(GpuSkinnedSlot {
                                    vb,
                                    vb_bytes,
                                    ib,
                                    ib_bytes,
                                    mat_buf,
                                    mat_bg,
                                    index_count: sm.indices.len() as u32,
                                    material: sm.material,
                                    base_color_rgb: sm.base_color_rgb,
                                    uses_hair_tint: sm.uses_hair_tint,
                                    roughness: sm.roughness,
                                    metallic: sm.metallic,
                                    alpha_mode: sm.alpha_mode,
                                    double_sided: sm.double_sided,
                                    is_scanned_asset: sm.is_scanned_asset,
                                });
                            }
                            self.cc0_gpu_cache = Some((geom_key, gpu_slots));
                        }

                        let skin_frame = cc0.build_gpu_skinning_frame(
                            &self.cc0_config,
                            blendshapes,
                            gaze,
                            head_yaw_deg,
                            head_pitch_deg,
                            head_roll_deg,
                            time_secs,
                            speech_energy,
                        );
                        eye_l = skin_frame.eye_centers[0];
                        eye_r = skin_frame.eye_centers[1];
                        eye_rad = skin_frame.eye_radius;

                        if !skin_frame.bone_matrices.is_empty() {
                            queue.write_buffer(
                                &self.bone_buf,
                                0,
                                bytemuck::cast_slice(&skin_frame.bone_matrices),
                            );
                        }

                        if let Some((_, ref slots)) = self.cc0_gpu_cache {
                            for slot in slots {
                                let rgb = if slot.uses_hair_tint {
                                    self.cc0_config.hair_rgb
                                } else {
                                    slot.base_color_rgb
                                };
                                let fourth_w = match slot.material {
                                    MaterialKind::Skin => self.cc0_config.blush,
                                    MaterialKind::EyeInner => skin_frame.blink_m,
                                    MaterialKind::Teeth | MaterialKind::GumsTongue => {
                                        skin_frame.mouth_open
                                    }
                                    _ => 1.0,
                                };
                                let scanned_or_cutout = match slot.material {
                                    MaterialKind::Skin | MaterialKind::EyeInner => {
                                        if slot.is_scanned_asset {
                                            1.0
                                        } else {
                                            0.0
                                        }
                                    }
                                    _ => {
                                        if slot.alpha_mode == AlphaMode::AlphaCutout {
                                            1.0
                                        } else {
                                            0.0
                                        }
                                    }
                                };
                                let mat_ubo = MaterialUniforms {
                                    base_color: [
                                        types::srgb_u8_to_linear(rgb[0]),
                                        types::srgb_u8_to_linear(rgb[1]),
                                        types::srgb_u8_to_linear(rgb[2]),
                                        fourth_w,
                                    ],
                                    params: [
                                        slot.roughness,
                                        slot.metallic,
                                        (slot.material as u32) as f32,
                                        scanned_or_cutout,
                                    ],
                                };
                                queue.write_buffer(
                                    &slot.mat_buf,
                                    0,
                                    bytemuck::bytes_of(&mat_ubo),
                                );
                            }
                        }
                        draw_source = ActiveDrawSource::SkinnedCc0;
                    }
                }

                // Dual-Path CPU Fallback: Custom `.glb` Morph Targets or Fallback Sculpted Bust
                if matches!(draw_source, ActiveDrawSource::None) {
                    let scene = if let Some(ref gltf) = self.custom_gltf {
                        gltf.build_posed_scene(
                            blendshapes,
                            head_yaw_deg.to_radians(),
                            (-head_pitch_deg).to_radians(),
                            head_roll_deg.to_radians(),
                        )
                    } else {
                        build_fallback_sculpted_bust(blendshapes, gaze)
                    };

                    eye_l = scene.eye_centers[0];
                    eye_r = scene.eye_centers[1];
                    eye_rad = scene.eye_radius;

                    let mut active_slot_idx = 0usize;
                    for sm in &scene.submeshes {
                        if sm.indices.is_empty() || sm.positions.is_empty() {
                            continue;
                        }
                        let (verts, idxs) = sm.pack_vertices_and_indices();
                        let vb_bytes = std::mem::size_of_val(verts.as_slice()) as u64;
                        let ib_bytes = std::mem::size_of_val(idxs.as_slice()) as u64;

                        let fourth_w = match sm.material {
                            MaterialKind::Skin => self.cc0_config.blush,
                            MaterialKind::EyeInner => 0.0,
                            _ => 1.0,
                        };
                        let scanned_or_cutout = match sm.material {
                            MaterialKind::Skin | MaterialKind::EyeInner => {
                                if sm.is_scanned_asset {
                                    1.0
                                } else {
                                    0.0
                                }
                            }
                            _ => {
                                if sm.alpha_mode == AlphaMode::AlphaCutout {
                                    1.0
                                } else {
                                    0.0
                                }
                            }
                        };

                        let mat_ubo = MaterialUniforms {
                            base_color: [
                                types::srgb_u8_to_linear(sm.base_color_rgb[0]),
                                types::srgb_u8_to_linear(sm.base_color_rgb[1]),
                                types::srgb_u8_to_linear(sm.base_color_rgb[2]),
                                fourth_w,
                            ],
                            params: [
                                sm.roughness,
                                sm.metallic,
                                (sm.material as u32) as f32,
                                scanned_or_cutout,
                            ],
                        };

                        Self::populate_cached_tex(
                            &mut self.tex_cache,
                            device,
                            queue,
                            &sm.custom_albedo,
                        );
                        Self::populate_cached_tex(
                            &mut self.tex_cache,
                            device,
                            queue,
                            &sm.custom_normal,
                        );
                        let albedo_id = sm.custom_albedo.as_ref().map(|t| t.id);
                        let normal_id = sm.custom_normal.as_ref().map(|t| t.id);
                        let albedo_view = albedo_id
                            .and_then(|id| self.tex_cache.get(&id))
                            .map(|c| &c.view)
                            .unwrap_or(&self.white_srgb.view);
                        let normal_view = normal_id
                            .and_then(|id| self.tex_cache.get(&id))
                            .map(|c| &c.view)
                            .unwrap_or(&self.flat_normal.view);

                        if active_slot_idx < self.submesh_slots.len() {
                            let slot = &mut self.submesh_slots[active_slot_idx];
                            if vb_bytes > slot.vb_cap_bytes {
                                slot.vb =
                                    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                                        label: Some("pbr_sm_vb"),
                                        contents: bytemuck::cast_slice(&verts),
                                        usage: wgpu::BufferUsages::VERTEX
                                            | wgpu::BufferUsages::COPY_DST,
                                    });
                                slot.vb_cap_bytes = vb_bytes;
                            } else {
                                queue.write_buffer(&slot.vb, 0, bytemuck::cast_slice(&verts));
                            }
                            slot.vb_used_bytes = vb_bytes;

                            if ib_bytes > slot.ib_cap_bytes {
                                slot.ib =
                                    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                                        label: Some("pbr_sm_ib"),
                                        contents: bytemuck::cast_slice(&idxs),
                                        usage: wgpu::BufferUsages::INDEX
                                            | wgpu::BufferUsages::COPY_DST,
                                    });
                                slot.ib_cap_bytes = ib_bytes;
                            } else {
                                queue.write_buffer(&slot.ib, 0, bytemuck::cast_slice(&idxs));
                            }
                            slot.ib_used_bytes = ib_bytes;

                            queue.write_buffer(&slot.mat_buf, 0, bytemuck::bytes_of(&mat_ubo));
                            if slot.albedo_tex_id != albedo_id || slot.normal_tex_id != normal_id {
                                slot.mat_bg =
                                    device.create_bind_group(&wgpu::BindGroupDescriptor {
                                        label: Some("pbr_mat_bg"),
                                        layout: &self.mat_bgl,
                                        entries: &[
                                            wgpu::BindGroupEntry {
                                                binding: 0,
                                                resource: slot.mat_buf.as_entire_binding(),
                                            },
                                            wgpu::BindGroupEntry {
                                                binding: 1,
                                                resource: wgpu::BindingResource::TextureView(
                                                    albedo_view,
                                                ),
                                            },
                                            wgpu::BindGroupEntry {
                                                binding: 2,
                                                resource: wgpu::BindingResource::TextureView(
                                                    normal_view,
                                                ),
                                            },
                                            wgpu::BindGroupEntry {
                                                binding: 3,
                                                resource: wgpu::BindingResource::Sampler(
                                                    &self.mat_sampler,
                                                ),
                                            },
                                        ],
                                    });
                                slot.albedo_tex_id = albedo_id;
                                slot.normal_tex_id = normal_id;
                            }
                            slot.index_count = idxs.len() as u32;
                            slot.alpha_mode = sm.alpha_mode;
                            slot.double_sided = sm.double_sided;
                        } else {
                            let vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                                label: Some("pbr_sm_vb"),
                                contents: bytemuck::cast_slice(&verts),
                                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                            });
                            let ib = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                                label: Some("pbr_sm_ib"),
                                contents: bytemuck::cast_slice(&idxs),
                                usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
                            });
                            let mat_buf =
                                device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                                    label: Some("pbr_mat_ubo"),
                                    contents: bytemuck::bytes_of(&mat_ubo),
                                    usage: wgpu::BufferUsages::UNIFORM
                                        | wgpu::BufferUsages::COPY_DST,
                                });
                            let mat_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                                label: Some("pbr_mat_bg"),
                                layout: &self.mat_bgl,
                                entries: &[
                                    wgpu::BindGroupEntry {
                                        binding: 0,
                                        resource: mat_buf.as_entire_binding(),
                                    },
                                    wgpu::BindGroupEntry {
                                        binding: 1,
                                        resource: wgpu::BindingResource::TextureView(albedo_view),
                                    },
                                    wgpu::BindGroupEntry {
                                        binding: 2,
                                        resource: wgpu::BindingResource::TextureView(normal_view),
                                    },
                                    wgpu::BindGroupEntry {
                                        binding: 3,
                                        resource: wgpu::BindingResource::Sampler(&self.mat_sampler),
                                    },
                                ],
                            });
                            self.submesh_slots.push(SubMeshGpuSlot {
                                vb,
                                vb_cap_bytes: vb_bytes,
                                vb_used_bytes: vb_bytes,
                                ib,
                                ib_cap_bytes: ib_bytes,
                                ib_used_bytes: ib_bytes,
                                mat_buf,
                                mat_bg,
                                albedo_tex_id: albedo_id,
                                normal_tex_id: normal_id,
                                index_count: idxs.len() as u32,
                                alpha_mode: sm.alpha_mode,
                                double_sided: sm.double_sided,
                            });
                        }
                        active_slot_idx += 1;
                    }
                    draw_source = ActiveDrawSource::SubMeshes(active_slot_idx);
                }
            }
            AvatarRenderMode::PhotorealUvLikeness => {
                let drive = PhotorealFrameDrive::from_live_rig(
                    head_yaw_deg,
                    head_pitch_deg,
                    head_roll_deg,
                    blendshapes,
                    gaze,
                    time_secs,
                );
                let (pw, ph, rgba) = self.active_persona_rig.synthesize_frame_rgba(&drive);
                let need_alloc = match self.persona_gpu_tex {
                    Some((cw, ch, _, _)) => cw != pw || ch != ph,
                    None => true,
                };
                if need_alloc {
                    let tex = device.create_texture(&wgpu::TextureDescriptor {
                        label: Some("photoreal_persona_live_tex"),
                        size: wgpu::Extent3d {
                            width: pw.max(1),
                            height: ph.max(1),
                            depth_or_array_layers: 1,
                        },
                        mip_level_count: 1,
                        sample_count: 1,
                        dimension: wgpu::TextureDimension::D2,
                        format: wgpu::TextureFormat::Rgba8UnormSrgb,
                        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                        view_formats: &[],
                    });
                    let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
                    self.persona_gpu_tex = Some((pw, ph, tex, view));
                    self.persona_tex_gen = self.persona_tex_gen.wrapping_add(1).max(1);
                }
                if let Some((cw, ch, ref tex, ref p_view)) = self.persona_gpu_tex {
                    queue.write_texture(
                        wgpu::TexelCopyTextureInfo {
                            texture: tex,
                            mip_level: 0,
                            origin: wgpu::Origin3d::ZERO,
                            aspect: wgpu::TextureAspect::All,
                        },
                        rgba,
                        wgpu::TexelCopyBufferLayout {
                            offset: 0,
                            bytes_per_row: Some(cw * 4),
                            rows_per_image: Some(ch),
                        },
                        wgpu::Extent3d {
                            width: cw,
                            height: ch,
                            depth_or_array_layers: 1,
                        },
                    );

                    let card_aspect = (cw as f32) / (ch.max(1) as f32);
                    let half_h = 1.04f32;
                    let half_w = half_h * card_aspect;
                    let cy = self.camera_orbit.target_y;
                    let quad_verts = [
                        PbrVertex {
                            position: [-half_w, cy - half_h, 0.0],
                            normal: [0.0, 0.0, 1.0],
                            uv: [0.0, 1.0],
                            tangent: [1.0, 0.0, 0.0, 1.0],
                            color: [1.0, 1.0, 1.0, 1.0],
                        },
                        PbrVertex {
                            position: [half_w, cy - half_h, 0.0],
                            normal: [0.0, 0.0, 1.0],
                            uv: [1.0, 1.0],
                            tangent: [1.0, 0.0, 0.0, 1.0],
                            color: [1.0, 1.0, 1.0, 1.0],
                        },
                        PbrVertex {
                            position: [half_w, cy + half_h, 0.0],
                            normal: [0.0, 0.0, 1.0],
                            uv: [1.0, 0.0],
                            tangent: [1.0, 0.0, 0.0, 1.0],
                            color: [1.0, 1.0, 1.0, 1.0],
                        },
                        PbrVertex {
                            position: [-half_w, cy + half_h, 0.0],
                            normal: [0.0, 0.0, 1.0],
                            uv: [0.0, 0.0],
                            tangent: [1.0, 0.0, 0.0, 1.0],
                            color: [1.0, 1.0, 1.0, 1.0],
                        },
                    ];
                    let quad_idxs: [u32; 6] = [0, 1, 2, 0, 2, 3];
                    let vb_bytes = std::mem::size_of_val(&quad_verts) as u64;
                    let ib_bytes = std::mem::size_of_val(&quad_idxs) as u64;
                    let mat_ubo = MaterialUniforms {
                        base_color: [1.0, 1.0, 1.0, 1.0],
                        params: [0.5, 0.0, (MaterialKind::PhotorealCard as u32) as f32, 0.0],
                    };

                    let need_slot_rebuild = match self.persona_quad_slot {
                        Some((gen, _)) => gen != self.persona_tex_gen,
                        None => true,
                    };
                    if need_slot_rebuild {
                        let vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                            label: Some("persona_card_vb"),
                            contents: bytemuck::cast_slice(&quad_verts),
                            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                        });
                        let ib = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                            label: Some("persona_card_ib"),
                            contents: bytemuck::cast_slice(&quad_idxs),
                            usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
                        });
                        let mat_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                            label: Some("persona_mat_ubo"),
                            contents: bytemuck::bytes_of(&mat_ubo),
                            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                        });
                        let mat_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                            label: Some("persona_mat_bg"),
                            layout: &self.mat_bgl,
                            entries: &[
                                wgpu::BindGroupEntry {
                                    binding: 0,
                                    resource: mat_buf.as_entire_binding(),
                                },
                                wgpu::BindGroupEntry {
                                    binding: 1,
                                    resource: wgpu::BindingResource::TextureView(p_view),
                                },
                                wgpu::BindGroupEntry {
                                    binding: 2,
                                    resource: wgpu::BindingResource::TextureView(&self.flat_normal.view),
                                },
                                wgpu::BindGroupEntry {
                                    binding: 3,
                                    resource: wgpu::BindingResource::Sampler(&self.mat_sampler),
                                },
                            ],
                        });
                        self.persona_quad_slot = Some((
                            self.persona_tex_gen,
                            SubMeshGpuSlot {
                                vb,
                                vb_cap_bytes: vb_bytes,
                                vb_used_bytes: vb_bytes,
                                ib,
                                ib_cap_bytes: ib_bytes,
                                ib_used_bytes: ib_bytes,
                                mat_buf,
                                mat_bg,
                                albedo_tex_id: None,
                                normal_tex_id: None,
                                index_count: 6,
                                alpha_mode: AlphaMode::AlphaBlend,
                                double_sided: true,
                            },
                        ));
                    } else if let Some((_, ref mut slot)) = self.persona_quad_slot {
                        queue.write_buffer(&slot.vb, 0, bytemuck::cast_slice(&quad_verts));
                    }
                    draw_source = ActiveDrawSource::PersonaQuad;
                }
            }
        }

        let key_dir = Vec3::new(0.42, 0.44, 0.79).normalize();
        let rim_dir = Vec3::new(-0.58, 0.35, -0.73).normalize();
        // Cyan/Emerald rim light — strictly zero purple/violet!
        let rim_rgb = if speaking {
            [0.08f32, 0.76, 0.56]
        } else {
            [0.12f32, 0.68, 0.84]
        };

        let global_ubo = GlobalUniforms {
            view_proj: view_proj.to_cols_2d(),
            cam_pos: [cam_eye[0], cam_eye[1], cam_eye[2], vw as f32],
            key_dir_int: [
                key_dir.x,
                key_dir.y,
                key_dir.z,
                if self.surface_is_srgb { 0.0 } else { 1.0 },
            ],
            key_color: [2.25, 2.14, 2.02, 1.05],
            rim_dir_int: [rim_dir.x, rim_dir.y, rim_dir.z, 0.68],
            rim_color: [
                rim_rgb[0],
                rim_rgb[1],
                rim_rgb[2],
                if is_overlay { 1.0 } else { 0.0 },
            ],
            bg_color: [0.014, 0.021, 0.032, 0.92],
            eye_left: [eye_l.x, eye_l.y, eye_l.z, eye_rad],
            eye_right: [eye_r.x, eye_r.y, eye_r.z, vh as f32],
        };
        queue.write_buffer(&self.global_buf, 0, bytemuck::bytes_of(&global_ubo));

        let clear_color = if is_overlay {
            wgpu::Color::TRANSPARENT
        } else {
            wgpu::Color {
                r: 0.014,
                g: 0.021,
                b: 0.032,
                a: 1.0,
            }
        };

        let mut rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("pbr_dual_avatar_pass"),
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

        if !is_overlay {
            rpass.set_pipeline(&self.backdrop_pipeline);
            rpass.set_bind_group(0, &self.global_bg, &[]);
            rpass.draw(0..3, 0..1);
        }

        match draw_source {
            ActiveDrawSource::SkinnedCc0 => {
                if let Some((_, ref skinned_slots)) = self.cc0_gpu_cache {
                    // Pass 1: Opaque & Alpha-Cutout GPU-skinned submeshes
                    for dc in skinned_slots {
                        if dc.alpha_mode == AlphaMode::AlphaBlend {
                            continue;
                        }
                        if dc.double_sided {
                            rpass.set_pipeline(&self.skinned_opaque_double_pipeline);
                        } else {
                            rpass.set_pipeline(&self.skinned_opaque_single_pipeline);
                        }
                        rpass.set_bind_group(0, &self.global_bg, &[]);
                        rpass.set_bind_group(1, &dc.mat_bg, &[]);
                        rpass.set_vertex_buffer(0, dc.vb.slice(..dc.vb_bytes));
                        rpass.set_index_buffer(dc.ib.slice(..dc.ib_bytes), wgpu::IndexFormat::Uint32);
                        rpass.draw_indexed(0..dc.index_count, 0, 0..1);
                    }
                    // Pass 2: Transparent GPU-skinned submeshes (Wet EyeCornea Catchlights)
                    for dc in skinned_slots {
                        if dc.alpha_mode != AlphaMode::AlphaBlend {
                            continue;
                        }
                        if dc.double_sided {
                            rpass.set_pipeline(&self.skinned_blend_double_pipeline);
                        } else {
                            rpass.set_pipeline(&self.skinned_blend_single_pipeline);
                        }
                        rpass.set_bind_group(0, &self.global_bg, &[]);
                        rpass.set_bind_group(1, &dc.mat_bg, &[]);
                        rpass.set_vertex_buffer(0, dc.vb.slice(..dc.vb_bytes));
                        rpass.set_index_buffer(dc.ib.slice(..dc.ib_bytes), wgpu::IndexFormat::Uint32);
                        rpass.draw_indexed(0..dc.index_count, 0, 0..1);
                    }
                }
            }
            ActiveDrawSource::SubMeshes(_) | ActiveDrawSource::PersonaQuad => {
                let draw_slots: &[SubMeshGpuSlot] = match draw_source {
                    ActiveDrawSource::SubMeshes(count) => &self.submesh_slots[..count],
                    ActiveDrawSource::PersonaQuad => self
                        .persona_quad_slot
                        .as_ref()
                        .map(|(_, s)| std::slice::from_ref(s))
                        .unwrap_or(&[]),
                    _ => &[],
                };

                // Pass 1: Opaque & Alpha-Cutout submeshes
                for dc in draw_slots {
                    if dc.alpha_mode == AlphaMode::AlphaBlend {
                        continue;
                    }
                    if dc.double_sided {
                        rpass.set_pipeline(&self.opaque_double_pipeline);
                    } else {
                        rpass.set_pipeline(&self.opaque_single_pipeline);
                    }
                    rpass.set_bind_group(0, &self.global_bg, &[]);
                    rpass.set_bind_group(1, &dc.mat_bg, &[]);
                    rpass.set_vertex_buffer(0, dc.vb.slice(..dc.vb_used_bytes));
                    rpass.set_index_buffer(
                        dc.ib.slice(..dc.ib_used_bytes),
                        wgpu::IndexFormat::Uint32,
                    );
                    rpass.draw_indexed(0..dc.index_count, 0, 0..1);
                }

                // Pass 2: Transparent submeshes (Wet EyeCornea Catchlights & Photoreal Card)
                for dc in draw_slots {
                    if dc.alpha_mode != AlphaMode::AlphaBlend {
                        continue;
                    }
                    if dc.double_sided {
                        rpass.set_pipeline(&self.blend_double_pipeline);
                    } else {
                        rpass.set_pipeline(&self.blend_single_pipeline);
                    }
                    rpass.set_bind_group(0, &self.global_bg, &[]);
                    rpass.set_bind_group(1, &dc.mat_bg, &[]);
                    rpass.set_vertex_buffer(0, dc.vb.slice(..dc.vb_used_bytes));
                    rpass.set_index_buffer(
                        dc.ib.slice(..dc.ib_used_bytes),
                        wgpu::IndexFormat::Uint32,
                    );
                    rpass.draw_indexed(0..dc.index_count, 0, 0..1);
                }
            }
            ActiveDrawSource::None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use impression_avatar_core::{CognitiveGazeState, TrueGazeSolver};

    #[test]
    fn cc0_rig_and_photoreal_personas_load_and_articulate() {
        let root = Path::new(r"d:\Projects\impressioncore");
        let mut bs = ArkIt52Weights::default();
        bs.set("jawOpen", 0.65);
        bs.set("mouthSmileLeft", 0.4);
        bs.set("mouthSmileRight", 0.4);
        let mut solver = TrueGazeSolver::new();
        let gaze = solver.step(0.016, 4.0, -2.0, 0.0, 0.0, CognitiveGazeState::Attentive);

        if let Some(dir) = discover_cc0_human_dir(root) {
            let rig = Cc0HumanRig::load_from_dir(&dir).expect("load CC0 163-bone rig");
            assert!(rig.skeleton.bones.len() >= 150);
            let scene = rig.build_posed_scene(
                &Cc0CharacterConfig::default(),
                &bs,
                &gaze,
                3.0,
                -1.5,
                0.0,
                1.0,
                0.5,
            );
            assert!(scene.submeshes.len() >= 6);

            // NOV-03 Parity Proof: GPU-skinned bone-matrix vertex transform matches CPU `build_posed_scene()`
            let rest_meshes = rig.build_rest_skinned_meshes(&Cc0CharacterConfig::default());
            let gpu_frame = rig.build_gpu_skinning_frame(
                &Cc0CharacterConfig::default(),
                &bs,
                &gaze,
                3.0,
                -1.5,
                0.0,
                1.0,
                0.5,
            );
            assert_eq!(rest_meshes.len(), scene.submeshes.len());
            assert_eq!(gpu_frame.bone_matrices.len(), rig.skeleton.bones.len());
            let body_cpu = &scene.submeshes[0];
            let body_gpu = &rest_meshes[0];
            assert_eq!(body_cpu.positions.len(), body_gpu.vertices.len());
            let mut max_err = 0.0f32;
            for (v_idx, v) in body_gpu.vertices.iter().enumerate().step_by(17) {
                let mut sx = 0.0f32;
                let mut sy = 0.0f32;
                let mut sz = 0.0f32;
                for k in 0..4 {
                    let w = v.weights[k];
                    if w > 0.0 {
                        let m = gpu_frame.bone_matrices[v.joints[k] as usize];
                        let px = m[0][0] * v.position[0]
                            + m[1][0] * v.position[1]
                            + m[2][0] * v.position[2]
                            + m[3][0];
                        let py = m[0][1] * v.position[0]
                            + m[1][1] * v.position[1]
                            + m[2][1] * v.position[2]
                            + m[3][1];
                        let pz = m[0][2] * v.position[0]
                            + m[1][2] * v.position[1]
                            + m[2][2] * v.position[2]
                            + m[3][2];
                        sx += px * w;
                        sy += py * w;
                        sz += pz * w;
                    }
                }
                let cpu_p = body_cpu.positions[v_idx];
                let err = ((sx - cpu_p.x).powi(2)
                    + (sy - cpu_p.y).powi(2)
                    + (sz - cpu_p.z).powi(2))
                .sqrt();
                max_err = max_err.max(err);
            }
            assert!(
                max_err < 1e-4,
                "GPU WGSL skinning diverged from CPU LBS by {max_err}"
            );
        }

        let mut persona = PhotorealPersonaRig::from_synthetic_studio(160, 160);
        let drive = PhotorealFrameDrive::from_live_rig(5.0, -2.0, 0.0, &bs, &gaze, 0.5);
        let (w, h, rgba) = persona.synthesize_frame_rgba(&drive);
        assert_eq!((w, h), (160, 160));
        assert_eq!(rgba.len(), 160 * 160 * 4);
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

        let mesh =
            gltf_pbr::load_gltf_avatar_from_bytes(&glb, "ic_test_triangle.glb", None).expect("parse minimal glb");
        assert_eq!(mesh.total_vertices, 3);
        assert_eq!(mesh.total_triangles, 1);
    }
}
