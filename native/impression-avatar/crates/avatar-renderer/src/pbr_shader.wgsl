// ImpressionCore Cinema PBR + Pre-Integrated Skin SSS + Two-Layer Eye + Kajiya-Kay Hair WGSL Shader
// Adapted from OpenAvatarStudio (MIT OR Apache-2.0) with premultiplied-alpha DWM overlay output
// and strict zero-purple studio lighting (warm key + cool cyan/emerald rim).

struct GlobalUniforms {
    view_proj: mat4x4<f32>,
    cam_pos: vec4<f32>,       // xyz = camera world pos, w = viewport width (px)
    key_dir_int: vec4<f32>,   // xyz = normalized toward key light, w = output_needs_srgb_encode (1/0)
    key_color: vec4<f32>,     // rgb = HDR key radiance, w = exposure
    rim_dir_int: vec4<f32>,   // xyz = normalized rim light dir, w = sss strength
    rim_color: vec4<f32>,     // rgb = HDR rim radiance (cyan/emerald, zero purple), w = overlay_mode (1=transparent, 0=studio)
    bg_color: vec4<f32>,      // rgb = linear studio backdrop, w = eye_wetness
    eye_left: vec4<f32>,      // xyz = left eye center, w = eye radius
    eye_right: vec4<f32>,     // xyz = right eye center, w = viewport height (px)
};

struct MaterialUniforms {
    base_color: vec4<f32>,    // rgb = linear tint, w = blush (Skin), blink override (EyeInner), mouth_open mult (Teeth/Tongue)
    params: vec4<f32>,        // x = roughness, y = metallic, z = mat_kind, w = scanned_or_cutout
};

@group(0) @binding(0) var<uniform> g: GlobalUniforms;
@group(0) @binding(1) var t_hdri: texture_2d<f32>;
@group(0) @binding(2) var s_hdri: sampler;
@group(0) @binding(3) var t_brdf: texture_2d<f32>;
@group(0) @binding(4) var<storage, read> bone_mats: array<mat4x4<f32>>;

@group(1) @binding(0) var<uniform> mat: MaterialUniforms;
@group(1) @binding(1) var t_albedo: texture_2d<f32>;
@group(1) @binding(2) var t_normal: texture_2d<f32>;
@group(1) @binding(3) var s_mat: sampler;

struct VertexIn {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) tangent: vec4<f32>,
    @location(4) color: vec4<f32>,
};

struct SkinnedVertexIn {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) tangent: vec4<f32>,
    @location(4) color: vec4<f32>,
    @location(5) joints: vec4<u32>,
    @location(6) weights: vec4<f32>,
};

struct VertexOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) tangent: vec4<f32>,
    @location(4) color: vec4<f32>,
};

const PI: f32 = 3.14159265;
const INV_TWO_PI: f32 = 0.15915494;
const INV_PI: f32 = 0.31830989;

fn linear_to_srgb_vec3(c: vec3<f32>) -> vec3<f32> {
    let cl = max(c, vec3<f32>(0.0));
    let lo = cl * 12.92;
    let hi = 1.055 * pow(cl, vec3<f32>(1.0 / 2.4)) - vec3<f32>(0.055);
    return select(lo, hi, cl > vec3<f32>(0.0031308));
}

fn aces_filmic(x_in: vec3<f32>) -> vec3<f32> {
    let x = max(x_in, vec3<f32>(0.0));
    let a = 2.51;
    let b = 0.03;
    let c = 2.43;
    let d = 0.59;
    let e = 0.14;
    return clamp((x * (a * x + b)) / (x * (c * x + d) + e), vec3<f32>(0.0), vec3<f32>(1.0));
}

fn finalize_output(hdr_linear: vec3<f32>, alpha_in: f32) -> vec4<f32> {
    let a = clamp(alpha_in, 0.0, 1.0);
    let mapped = aces_filmic(hdr_linear * g.key_color.w);
    let out_rgb = select(mapped, linear_to_srgb_vec3(mapped), g.key_dir_int.w > 0.5);
    return vec4<f32>(out_rgb * a, a);
}

@vertex
fn vs_backdrop(@builtin(vertex_index) vid: u32) -> @builtin(position) vec4<f32> {
    let x = f32((vid << 1u) & 2u) * 2.0 - 1.0;
    let y = f32(vid & 2u) * 2.0 - 1.0;
    return vec4<f32>(x, y, 0.99999, 1.0);
}

@fragment
fn fs_backdrop(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    if g.rim_color.w > 0.5 {
        discard;
    }
    let uv = pos.xy * vec2<f32>(1.0 / max(g.cam_pos.w, 1.0), 1.0 / max(g.eye_right.w, 1.0));
    let d = length((uv - vec2<f32>(0.53, 0.44)) * vec2<f32>(1.15, 0.95));
    let halo = pow(clamp(1.0 - d * 1.15, 0.0, 1.0), 2.2);
    let top_grad = clamp(1.0 - uv.y * 0.72, 0.0, 1.0);
    let base = g.bg_color.rgb;
    let col = base * (0.62 + 0.58 * top_grad) + (base * 0.85 + vec3<f32>(0.05, 0.08, 0.11)) * halo * 0.95;
    let out_rgb = select(col, linear_to_srgb_vec3(col), g.key_dir_int.w > 0.5);
    return vec4<f32>(out_rgb, 1.0);
}

@vertex
fn vs_main(in: VertexIn) -> VertexOut {
    var out: VertexOut;
    out.clip_pos = g.view_proj * vec4<f32>(in.position, 1.0);
    out.world_pos = in.position;
    out.normal = in.normal;
    out.uv = in.uv;
    out.tangent = in.tangent;
    out.color = in.color;
    return out;
}

@vertex
fn vs_skinned(in: SkinnedVertexIn) -> VertexOut {
    let max_idx = max(arrayLength(&bone_mats), 1u) - 1u;
    let m0 = bone_mats[min(in.joints.x, max_idx)];
    let m1 = bone_mats[min(in.joints.y, max_idx)];
    let m2 = bone_mats[min(in.joints.z, max_idx)];
    let m3 = bone_mats[min(in.joints.w, max_idx)];
    let skin_mat = m0 * in.weights.x + m1 * in.weights.y + m2 * in.weights.z + m3 * in.weights.w;

    let world_pos = (skin_mat * vec4<f32>(in.position, 1.0)).xyz;
    let rot3 = mat3x3<f32>(skin_mat[0].xyz, skin_mat[1].xyz, skin_mat[2].xyz);
    let n_raw = rot3 * in.normal;
    let n_len = length(n_raw);
    let n_world = select(vec3<f32>(0.0, 0.0, 1.0), n_raw / n_len, n_len > 1e-6);
    let t_raw = rot3 * in.tangent.xyz;
    let t_len = length(t_raw);
    let t_world = select(vec3<f32>(1.0, 0.0, 0.0), t_raw / t_len, t_len > 1e-6);

    var out: VertexOut;
    out.clip_pos = g.view_proj * vec4<f32>(world_pos, 1.0);
    out.world_pos = world_pos;
    out.normal = n_world;
    out.uv = in.uv;
    out.tangent = vec4<f32>(t_world, in.tangent.w);
    out.color = in.color;
    return out;
}

fn dir_to_equirect_uv(d: vec3<f32>) -> vec2<f32> {
    let n = normalize(d);
    let u = atan2(n.x, n.z) * INV_TWO_PI + 0.5;
    let v = 0.5 - asin(clamp(n.y, -1.0, 1.0)) * INV_PI;
    return vec2<f32>(u, v);
}

fn sample_hdri_prefiltered(d: vec3<f32>, roughness: f32) -> vec3<f32> {
    let uv = dir_to_equirect_uv(d);
    let spread = roughness * roughness * 0.14;
    if spread < 0.002 {
        return textureSampleLevel(t_hdri, s_hdri, uv, 0.0).rgb;
    }
    var acc = textureSampleLevel(t_hdri, s_hdri, uv, 0.0).rgb * 0.36;
    acc += textureSampleLevel(t_hdri, s_hdri, uv + vec2<f32>(spread, 0.0), 0.0).rgb * 0.16;
    acc += textureSampleLevel(t_hdri, s_hdri, uv - vec2<f32>(spread, 0.0), 0.0).rgb * 0.16;
    acc += textureSampleLevel(t_hdri, s_hdri, clamp(uv + vec2<f32>(0.0, spread * 0.7), vec2<f32>(0.0), vec2<f32>(1.0)), 0.0).rgb * 0.16;
    acc += textureSampleLevel(t_hdri, s_hdri, clamp(uv - vec2<f32>(0.0, spread * 0.7), vec2<f32>(0.0), vec2<f32>(1.0)), 0.0).rgb * 0.16;
    return acc;
}

fn preintegrated_skin_sss(ndotl: f32, curvature: f32, sss_amt: f32) -> vec3<f32> {
    let wrap = 0.32 * sss_amt;
    let diff = clamp((ndotl + wrap) / (1.0 + wrap), 0.0, 1.0);
    let bell = exp(-pow((ndotl - 0.08) * (3.2 - sss_amt * 1.1), 2.0));
    let bleed_r = bell * (0.15 + curvature * 0.20) * sss_amt;
    let bleed_g = bell * (0.06 + curvature * 0.08) * sss_amt;
    let bleed_b = bell * (0.03 + curvature * 0.04) * sss_amt;
    let r = clamp(diff + bleed_r, 0.0, 1.0);
    let gr = clamp(pow(diff, 1.06) + bleed_g, 0.0, 1.0);
    let b = clamp(pow(diff, 1.18) + bleed_b, 0.0, 1.0);
    return vec3<f32>(r, gr, b);
}

fn d_ggx(ndoth: f32, alpha: f32) -> f32 {
    let a2 = alpha * alpha;
    let d = ndoth * ndoth * (a2 - 1.0) + 1.0;
    return a2 / max(PI * d * d, 1e-5);
}

fn g_smith_schlick(ndotv: f32, ndotl: f32, rough: f32) -> f32 {
    let k = (rough + 1.0) * (rough + 1.0) * 0.125;
    let gv = ndotv / max(ndotv * (1.0 - k) + k, 1e-4);
    let gl = ndotl / max(ndotl * (1.0 - k) + k, 1e-4);
    return gv * gl;
}

fn fresnel_schlick(cos_t: f32, f0: vec3<f32>) -> vec3<f32> {
    return f0 + (vec3<f32>(1.0) - f0) * pow(clamp(1.0 - cos_t, 0.0, 1.0), 5.0);
}

fn ggx_specular(n: vec3<f32>, v: vec3<f32>, l: vec3<f32>, rough: f32, f0: vec3<f32>) -> vec3<f32> {
    let h = normalize(v + l);
    let ndoth = max(dot(n, h), 0.0);
    let ndotv = max(dot(n, v), 1e-4);
    let ndotl = max(dot(n, l), 0.0);
    let vdoth = max(dot(v, h), 0.0);
    let alpha = max(rough * rough, 0.002);
    let d = d_ggx(ndoth, alpha);
    let vis = g_smith_schlick(ndotv, ndotl, rough);
    let f = fresnel_schlick(vdoth, f0);
    return (d * vis * f) / max(4.0 * ndotv, 1e-4);
}

fn kajiya_kay_spec(t: vec3<f32>, h: vec3<f32>, shift: f32, power: f32, n: vec3<f32>) -> f32 {
    let ts = normalize(t + n * shift);
    let tdoth = dot(ts, h);
    let sin_th = sqrt(max(1.0 - tdoth * tdoth, 0.0));
    let dir_atten = smoothstep(-1.0, 0.0, tdoth);
    return dir_atten * pow(sin_th, power);
}

fn hash21(p: vec2<f32>) -> f32 {
    var q = fract(p * vec2<f32>(123.34, 456.21));
    q += dot(q, q + 45.32);
    return fract(q.x * q.y);
}

fn vnoise2(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    let a = hash21(i);
    let b = hash21(i + vec2<f32>(1.0, 0.0));
    let c = hash21(i + vec2<f32>(0.0, 1.0));
    let d = hash21(i + vec2<f32>(1.0, 1.0));
    return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}

fn charlie_sheen(ndoth: f32, rough: f32) -> f32 {
    let inv_r = 1.0 / max(rough * rough, 0.06);
    let sin2 = max(1.0 - ndoth * ndoth, 0.0);
    return (2.0 + inv_r) * pow(sin2, inv_r * 0.5) / (2.0 * PI);
}

@fragment
fn fs_main(in: VertexOut, @builtin(front_facing) front_facing: bool) -> @location(0) vec4<f32> {
    let tex_albedo = textureSample(t_albedo, s_mat, in.uv);
    let tex_normal = textureSample(t_normal, s_mat, in.uv);

    let kind = u32(mat.params.z + 0.5);

    // ------------------------------------------------------------------
    // Material 11: 60 FPS Photoreal Persona Card (Direct Photographic sRGB)
    // ------------------------------------------------------------------
    if kind == 11u {
        var card_alpha = tex_albedo.a;
        if g.rim_color.w > 0.5 {
            // Smooth circular/portrait silhouette feathering in F11 Transparent Companion Overlay
            let dx = (in.uv.x - 0.5) / 0.44;
            let dy = (in.uv.y - 0.50) / 0.47;
            let r = sqrt(dx * dx + dy * dy);
            card_alpha *= 1.0 - smoothstep(0.84, 1.0, r);
            if card_alpha < 0.02 {
                discard;
            }
        } else {
            // Crisp rounded studio portrait frame border
            let bx = abs(in.uv.x - 0.5) * 2.0;
            let by = abs(in.uv.y - 0.5) * 2.0;
            let corner = length(max(vec2<f32>(bx, by) - vec2<f32>(0.92, 0.92), vec2<f32>(0.0)));
            card_alpha *= 1.0 - smoothstep(0.065, 0.082, corner);
            if card_alpha < 0.02 {
                discard;
            }
        }
        let out_rgb = select(tex_albedo.rgb, linear_to_srgb_vec3(tex_albedo.rgb), g.key_dir_int.w > 0.5);
        return vec4<f32>(out_rgb * card_alpha, card_alpha);
    }

    let N_raw = normalize(in.normal) * select(-1.0, 1.0, front_facing);
    let t_proj = in.tangent.xyz - N_raw * dot(N_raw, in.tangent.xyz);
    let t_fb = select(vec3<f32>(1.0, 0.0, 0.0), vec3<f32>(0.0, 1.0, 0.0), abs(N_raw.y) < 0.9);
    let T_raw = normalize(select(cross(t_fb, N_raw), t_proj, dot(t_proj, t_proj) > 1e-6));
    let B_raw = normalize(cross(N_raw, T_raw) * select(-1.0, 1.0, in.tangent.w >= 0.0));
    let V = normalize(g.cam_pos.xyz - in.world_pos);
    let L = normalize(g.key_dir_int.xyz);
    let R_dir = normalize(g.rim_dir_int.xyz);
    let H = normalize(V + L);

    // ------------------------------------------------------------------
    // Material 0: Photorealistic Skin with Pre-Integrated Subsurface Scattering
    // ------------------------------------------------------------------
    if kind == 0u {
        let lip_mask = clamp(in.color.r, 0.0, 1.0);
        let is_scanned = mat.params.w > 0.5;
        let scanned_tinted = tex_albedo.rgb * mat.base_color.rgb;
        let blush_amt = clamp(mat.base_color.w, 0.0, 1.0);
        let eye_mid = (g.eye_left.xyz + g.eye_right.xyz) * 0.5;
        let cheek_dx = (abs(in.world_pos.x - eye_mid.x) - abs(g.eye_right.x - eye_mid.x) * 1.05) / 0.24;
        let cheek_dy = (in.world_pos.y - (eye_mid.y - 0.30)) / 0.16;
        let cheek_m = exp(-(cheek_dx * cheek_dx + cheek_dy * cheek_dy))
            * smoothstep(-0.15, 0.25, in.world_pos.z - eye_mid.z + 0.35);
        let blush_col = mix(scanned_tinted, scanned_tinted * vec3<f32>(1.16, 0.75, 0.72), blush_amt * cheek_m * 0.55);

        let mottle_w = vnoise2(in.uv * 24.0 + vec2<f32>(3.1, 7.4));
        let mottle_c = vnoise2(in.uv * 42.0 + vec2<f32>(11.2, 2.7));
        let dermal_tint = mix(vec3<f32>(0.955, 0.945, 0.940), vec3<f32>(1.045, 1.015, 0.992), mottle_w)
            * mix(vec3<f32>(0.975, 0.988, 1.005), vec3<f32>(1.025, 0.990, 0.980), mottle_c);
        let base_lin = select(
            mix(tex_albedo.rgb * mat.base_color.rgb, vec3<f32>(0.55, 0.24, 0.22), lip_mask * 0.65),
            mix(blush_col, blush_col * vec3<f32>(1.05, 0.76, 0.75), lip_mask * 0.42),
            is_scanned,
        ) * dermal_tint;

        let t_zone = exp(-pow((in.world_pos.x - eye_mid.x) / 0.22, 2.0))
            * smoothstep(eye_mid.y - 0.55, eye_mid.y + 0.55, in.world_pos.y);
        let rough_break = (vnoise2(in.uv * 110.0) - 0.5) * 0.07;
        let hairline_ao = select(1.0, 1.0 - 0.16 * smoothstep(eye_mid.y + 0.36, eye_mid.y + 0.58, in.world_pos.y), is_scanned);
        let ao_map = mix(0.65, 1.0, in.color.a) * mix(0.68, 1.0, in.color.g) * hairline_ao;
        let rough_map = clamp(mix(mat.params.x + rough_break - t_zone * 0.09, 0.22, lip_mask * 0.76), 0.16, 0.92);
        let translucency = clamp(in.color.b, 0.22, 1.0);
        let sebum = clamp(0.20 + t_zone * 0.22 + lip_mask * 0.48, 0.0, 1.0);

        let p_uv1 = in.uv * 280.0;
        let p_uv2 = in.uv * 610.0;
        let p_dx = (vnoise2(p_uv1 + vec2<f32>(0.18, 0.0)) - vnoise2(p_uv1 - vec2<f32>(0.18, 0.0))) * 0.15
            + (vnoise2(p_uv2 + vec2<f32>(0.18, 0.0)) - vnoise2(p_uv2 - vec2<f32>(0.18, 0.0))) * 0.09;
        let p_dy = (vnoise2(p_uv1 + vec2<f32>(0.0, 0.18)) - vnoise2(p_uv1 - vec2<f32>(0.0, 0.18))) * 0.15
            + (vnoise2(p_uv2 + vec2<f32>(0.0, 0.18)) - vnoise2(p_uv2 - vec2<f32>(0.0, 0.18))) * 0.09;
        let pore_scale = mix(1.0, 0.18, lip_mask);
        var n_ts = tex_normal.xyz * 2.0 - vec3<f32>(1.0);
        n_ts.x = n_ts.x * 0.52 + p_dx * pore_scale;
        n_ts.y = n_ts.y * 0.52 + p_dy * pore_scale;
        let N = normalize(T_raw * n_ts.x + B_raw * n_ts.y + N_raw * max(n_ts.z, 0.38));

        let ndotl = dot(N, L);
        let ndotv = max(dot(N, V), 1e-4);
        let dN = length(fwidth(N));
        let dP = max(length(fwidth(in.world_pos)), 1e-4);
        let curvature = clamp(dN / dP * 0.25, 0.0, 1.0);

        let sss_amt = g.rim_dir_int.w;
        let sss_diff = preintegrated_skin_sss(ndotl, curvature, sss_amt);
        let direct_diff = base_lin * sss_diff * g.key_color.rgb * 0.66;

        let fill_dir = normalize(vec3<f32>(-L.x * 0.85, 0.22, 0.55));
        let fill_wrap = clamp(dot(N, fill_dir) * 0.52 + 0.48, 0.0, 1.0);
        let fill_diff = base_lin * vec3<f32>(0.18, 0.21, 0.25) * fill_wrap * ao_map * 0.40;

        let back_dot = pow(clamp(dot(V, -L + N * 0.32), 0.0, 1.0), 3.0);
        let sss_trans = base_lin * vec3<f32>(1.0, 0.24, 0.08) * back_dot * translucency * sss_amt * g.key_color.rgb * 0.68;

        let f0 = vec3<f32>(0.028);
        let spec_primary = ggx_specular(N, V, L, rough_map, f0);
        let spec_sebum = ggx_specular(N, V, L, max(rough_map * 0.48, 0.14), vec3<f32>(0.036)) * (0.16 + sebum * 0.34);
        let direct_spec = (spec_primary + spec_sebum) * g.key_color.rgb * max(ndotl, 0.0) * 0.34;

        let rim_f = pow(1.0 - ndotv, 3.4) * clamp(dot(N, R_dir) * 0.65 + 0.35, 0.0, 1.0);
        let rim_light = g.rim_color.rgb * rim_f * (base_lin * 0.58 + vec3<f32>(0.10)) * 0.26;

        let irr = sample_hdri_prefiltered(N, 0.92);
        let env_spec = sample_hdri_prefiltered(reflect(-V, N), rough_map);
        let brdf = textureSampleLevel(t_brdf, s_mat, vec2<f32>(ndotv, rough_map), 0.0).rgb;
        let ibl_diff = base_lin * irr * 0.38 * ao_map;
        let ibl_spec = env_spec * (f0 * brdf.r + brdf.g) * (0.36 + sebum * 0.22) * ao_map;
        let peach = pow(1.0 - ndotv, 4.4) * 0.035 * irr;

        let col = direct_diff + fill_diff + sss_trans + direct_spec + rim_light + ibl_diff + ibl_spec + peach;
        return finalize_output(col, 1.0);
    }

    // ------------------------------------------------------------------
    // Material 1: Inner Eye (Vascular Sclera + Refracted Concave Scanned Iris)
    // ------------------------------------------------------------------
    if kind == 1u {
        let is_scanned_eye = mat.params.w > 0.5;
        let is_iris = in.color.r > 0.5;
        let blink = clamp(max(in.color.g, mat.base_color.w), 0.0, 1.0);
        let local_y = in.color.b;
        var sample_uv = in.uv;
        if is_iris {
            let refr = refract(-V, N_raw, 1.0 / 1.376);
            let iris_shift = refr.xy * select(0.030, 0.018, is_scanned_eye);
            sample_uv = clamp(in.uv + iris_shift, vec2<f32>(0.005, 0.005), vec2<f32>(0.995, 0.995));
        }
        let sampled_eye = textureSampleLevel(t_albedo, s_mat, sample_uv, 0.0).rgb;
        var eye_lin = pow(sampled_eye, vec3<f32>(1.12)) * mat.base_color.rgb;
        if is_scanned_eye {
            // Natural steel-blue iris balance (strictly zero purple/violet)
            let cyan_excess = clamp((sampled_eye.g + sampled_eye.b) * 0.5 - sampled_eye.r * 1.12, 0.0, 1.0);
            let iris_w = smoothstep(0.04, 0.22, cyan_excess);
            let natural_sample = mix(sampled_eye, sampled_eye * vec3<f32>(0.78, 0.86, 0.96), iris_w * 0.65);
            eye_lin = pow(natural_sample, vec3<f32>(1.24)) * mat.base_color.rgb * 0.90;
        }
        let ndotl_s = clamp(dot(N_raw, L) * 0.58 + 0.42, 0.0, 1.0);
        let eye_atlas_ctr = select(vec2<f32>(0.29, 0.71), vec2<f32>(0.71, 0.29), in.uv.x > in.uv.y);
        let caustic = select(0.0, pow(clamp(dot(-L.xy, (in.uv - eye_atlas_ctr) * 4.0), 0.0, 1.0), 2.5) * 0.14, is_iris);
        let lid_shadow = mix(vec3<f32>(1.0), vec3<f32>(0.28, 0.24, 0.22), smoothstep(0.18, 0.82, local_y))
            * mix(1.0, 0.60, smoothstep(-0.32, -0.88, local_y))
            * (1.0 - blink * 0.78);
        let irr = sample_hdri_prefiltered(N_raw, 0.75);
        let col = eye_lin * (g.key_color.rgb * ndotl_s * 0.44 + irr * 0.48 + vec3<f32>(caustic) * g.key_color.rgb) * lid_shadow;
        return finalize_output(col, 1.0);
    }

    // ------------------------------------------------------------------
    // Material 2: Transparent Wet Cornea Dome (Razor-Sharp Catchlights)
    // ------------------------------------------------------------------
    if kind == 2u {
        let wetness = g.bg_color.w;
        let ndotv = max(dot(N_raw, V), 1e-4);
        let R = reflect(-V, N_raw);
        let fres = 0.018 + (1.0 - 0.018) * pow(1.0 - ndotv, 5.0);
        let spec_k = ggx_specular(N_raw, V, L, 0.028, vec3<f32>(0.05)) * g.key_color.rgb * 1.45;
        let env_r = sample_hdri_prefiltered(R, 0.05) * fres * 0.42;
        let catch1 = smoothstep(0.986, 0.995, dot(R, L)) * 3.8;
        let fill_dir = normalize(vec3<f32>(-0.52, 0.36, 0.77));
        let catch2 = smoothstep(0.993, 0.998, dot(R, fill_dir)) * 1.6;
        let catch_col = g.key_color.rgb * catch1 + vec3<f32>(0.85, 0.94, 1.0) * catch2;
        let col = (spec_k + env_r + catch_col) * wetness;
        let alpha = clamp((fres * 0.28 + min(catch1 + catch2, 0.92) + min(length(spec_k) * 0.25, 0.5)) * wetness, 0.0, 0.95);
        return finalize_output(col, alpha);
    }

    // ------------------------------------------------------------------
    // Material 6 & 9: Full-Color sRGB Textured Hair / Brow / Lash Cards
    // ------------------------------------------------------------------
    if kind == 9u || kind == 6u {
        let alpha = tex_albedo.a * in.color.a;
        if mat.params.w > 0.0 && alpha < 0.08 {
            discard;
        }
        let tex_luma = dot(tex_albedo.rgb, vec3<f32>(0.299, 0.587, 0.114));
        let luma_detail = clamp(tex_luma / 0.28, 0.52, 1.24);
        let micro_strand = vnoise2(vec2<f32>(in.uv.x * 320.0, in.uv.y * 22.0));
        let micro_fine = vnoise2(vec2<f32>(in.uv.x * 760.0, in.uv.y * 42.0));
        let strand_var = 0.76 + micro_strand * 0.32 + (micro_fine - 0.5) * 0.14;
        let tint_base = mat.base_color.rgb * in.color.rgb;
        let hair_base = (tint_base * luma_detail + vec3<f32>(0.010, 0.008, 0.007)) * strand_var;

        let head_ctr = (g.eye_left.xyz + g.eye_right.xyz) * 0.5 + vec3<f32>(0.0, 0.18, -0.35);
        let N_dome = normalize(in.world_pos - head_ctr);
        let N_smooth = normalize(mix(N_raw, N_dome, 0.34));
        var nh_ts = tex_normal.xyz * 2.0 - vec3<f32>(1.0);
        nh_ts.x *= 0.65;
        nh_ts.y *= 0.65;
        let N_mapped = normalize(T_raw * nh_ts.x + B_raw * nh_ts.y + N_smooth * max(nh_ts.z, 0.45));

        let flow_ref = vec3<f32>(0.0, -1.0, 0.15);
        let t_h = flow_ref - N_mapped * dot(N_mapped, flow_ref);
        let T_hair = normalize(select(vec3<f32>(1.0, 0.0, 0.0), t_h, dot(t_h, t_h) > 1e-5));
        let N_fiber = normalize(N_mapped + (T_raw * ((micro_fine - 0.5) * 0.18)));

        let ndotl_wrap = clamp(dot(N_fiber, L) * 0.60 + 0.40, 0.0, 1.0);
        let spec1 = kajiya_kay_spec(T_hair, H, -0.06 + (micro_strand - 0.5) * 0.08, 128.0, N_fiber);
        let spec2 = kajiya_kay_spec(T_hair, H, 0.13 + (micro_strand - 0.5) * 0.08, 42.0, N_fiber);
        let sheen_col = mix(hair_base * 2.2, vec3<f32>(0.62, 0.48, 0.38), 0.35);
        let direct = hair_base * g.key_color.rgb * ndotl_wrap * 0.74
            + vec3<f32>(0.68, 0.62, 0.56) * spec1 * g.key_color.rgb * 0.055
            + sheen_col * spec2 * g.key_color.rgb * 0.085;
        let rim_f = pow(1.0 - max(dot(N_smooth, V), 0.0), 3.2);
        let rim = rim_f * g.rim_color.rgb * (hair_base + vec3<f32>(0.03, 0.025, 0.02)) * 0.22;
        let irr = sample_hdri_prefiltered(N_smooth, 0.85);
        let col = direct + rim + hair_base * irr * 0.46;
        let out_a = select(1.0, clamp(alpha * 1.4, 0.0, 1.0), mat.params.w > 0.0);
        return finalize_output(col, out_a);
    }

    // ------------------------------------------------------------------
    // Material 10: Woven Cloth / Clothing (Scanned Normal + Charlie Sheen)
    // ------------------------------------------------------------------
    if kind == 10u {
        var nc_ts = tex_normal.xyz * 2.0 - vec3<f32>(1.0);
        nc_ts.x *= 0.85;
        nc_ts.y *= 0.85;
        let N_c = normalize(T_raw * nc_ts.x + B_raw * nc_ts.y + N_raw * max(nc_ts.z, 0.35));
        let rough_c = clamp(mat.params.x, 0.68, 0.96);
        let base_c = tex_albedo.rgb * mat.base_color.rgb * 1.05 + vec3<f32>(0.012, 0.015, 0.020);
        let ndotl = max(dot(N_c, L), 0.0);
        let ndotl_wrap = clamp(dot(N_c, L) * 0.65 + 0.35, 0.0, 1.0);
        let ndotv = max(dot(N_c, V), 1e-4);
        let ndoth = max(dot(N_c, H), 0.0);
        let sheen = charlie_sheen(ndoth, 0.62) * pow(1.0 - ndotv, 2.5) * 0.08;
        let sheen_col = mix(base_c, vec3<f32>(0.78, 0.84, 0.90), 0.28);
        let direct = base_c * g.key_color.rgb * ndotl_wrap * 0.80
            + sheen_col * sheen * g.key_color.rgb * ndotl;
        let irr = sample_hdri_prefiltered(N_c, rough_c);
        let rim = pow(1.0 - ndotv, 3.2) * g.rim_color.rgb * (base_c + vec3<f32>(0.03)) * 0.20;
        return finalize_output(direct + base_c * irr * 0.52 + rim, 1.0);
    }

    // ------------------------------------------------------------------
    // Material 4 & 5: Oral Cavity (Teeth & Gums/Tongue) with Mouth-Open AO
    // ------------------------------------------------------------------
    if kind == 4u || kind == 5u {
        let mouth_open = clamp(in.color.a * mat.base_color.w, 0.0, 1.0);
        let oral_ao = mix(0.12, 0.94, smoothstep(0.03, 0.42, mouth_open));
        let rough_o = clamp(mat.params.x, 0.12, 0.42);
        let tint_o = select(vec3<f32>(1.0, 0.86, 0.84), vec3<f32>(0.95, 0.92, 0.87), kind == 4u);
        let base_o = mat.base_color.rgb * tex_albedo.rgb * tint_o;
        let ndotl_o = max(dot(N_raw, L), 0.0);
        let spec_o = ggx_specular(N_raw, V, L, rough_o, vec3<f32>(0.04)) * g.key_color.rgb * 0.65;
        let irr_o = sample_hdri_prefiltered(N_raw, 0.82);
        let col_o = (base_o * g.key_color.rgb * ndotl_o * 0.68 + spec_o + base_o * irr_o * 0.44) * oral_ao;
        return finalize_output(col_o, 1.0);
    }

    // ------------------------------------------------------------------
    // Material 7: Standard PBR (Custom .glb / .vrm & Accessories)
    // ------------------------------------------------------------------
    let alpha_std = tex_albedo.a * in.color.a;
    if mat.params.w > 0.0 && alpha_std < 0.08 {
        discard;
    }
    let rough = clamp(mat.params.x, 0.05, 0.96);
    let metal = clamp(mat.params.y, 0.0, 1.0);
    let base_c = mat.base_color.rgb * in.color.rgb * tex_albedo.rgb;
    let f0 = mix(vec3<f32>(0.04), base_c, metal);
    let ndotl = max(dot(N_raw, L), 0.0);
    let ndotv = max(dot(N_raw, V), 1e-4);
    let diff_w = (1.0 - metal) * base_c * INV_PI;
    let spec_d = ggx_specular(N_raw, V, L, rough, f0);
    let direct = (diff_w * PI * 0.86 + spec_d) * g.key_color.rgb * ndotl;
    let irr = sample_hdri_prefiltered(N_raw, 0.92);
    let env_s = sample_hdri_prefiltered(reflect(-V, N_raw), rough);
    let brdf = textureSampleLevel(t_brdf, s_mat, vec2<f32>(ndotv, rough), 0.0).rgb;
    let ibl = base_c * (1.0 - metal) * irr * 0.56 + env_s * (f0 * brdf.r + brdf.g);
    let rim = pow(1.0 - ndotv, 3.0) * g.rim_color.rgb * 0.16;
    return finalize_output(direct + ibl + rim, alpha_std);
}
