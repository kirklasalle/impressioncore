//! 60+ FPS 2.5D Multi-Expression Photoreal Persona & Official Virtual ID Portrait Animator
//! adapted from OpenAvatarStudio (MIT OR Apache-2.0) — `0 MiB` CUDA compute contention.

use std::fs;
use std::path::{Path, PathBuf};

use impression_avatar_core::{ArkIt52Weights, GazeKinematicsStep};
use serde::{Deserialize, Serialize};

const GRID_N: usize = 64;
type Top2Blend = (usize, f32, Option<(usize, f32)>);

#[derive(Debug, Clone)]
pub struct PersonaEntry {
    pub label: String,
    pub path: PathBuf,
}

pub fn discover_studio_personas(repo_root: &Path) -> Vec<PersonaEntry> {
    let mut list = Vec::new();
    let mut dirs = vec![repo_root.join("static").join("personas")];
    if let Ok(oa_dir) = std::env::var("IMPRESSIONCORE_OPENAVATAR_DIR") {
        let base = PathBuf::from(oa_dir);
        dirs.push(base.join("app").join("assets").join("personas"));
        dirs.push(base.join("personas"));
    }
    if let Some(parent) = repo_root.parent() {
        dirs.push(
            parent
                .join("OpenAvatarStudio")
                .join("app")
                .join("assets")
                .join("personas"),
        );
    }
    let known = [
        ("marcus_studio.jpg", "Marcus (Studio Photoreal)"),
        ("krista_nexus_studio.jpg", "KristaNexus (12-State Multi-Expression)"),
        ("krista_nexus_hd.jpg", "KristaNexus (Executive HD)"),
        ("elena_studio.jpg", "Elena (Studio Photoreal)"),
    ];
    for dir in &dirs {
        for (fname, label) in known {
            let p = dir.join(fname);
            if p.is_file() && !list.iter().any(|e: &PersonaEntry| e.label == label) {
                list.push(PersonaEntry {
                    label: label.to_string(),
                    path: p,
                });
            }
        }
    }
    list
}

#[derive(Debug, Clone, Default)]
pub struct PhotorealFrameDrive {
    pub pitch_deg: f32,
    pub yaw_deg: f32,
    pub roll_deg: f32,
    pub jaw_open: f32,
    pub smile: f32,
    pub lip_round: f32,
    pub lip_wide: f32,
    pub brow_raise: f32,
    pub brow_furrow: f32,
    pub blink_left: f32,
    pub blink_right: f32,
    pub gaze_x: f32,
    pub gaze_y: f32,
    pub breath: f32,
}

impl PhotorealFrameDrive {
    pub fn from_live_rig(
        head_yaw_deg: f32,
        head_pitch_deg: f32,
        head_roll_deg: f32,
        bs: &ArkIt52Weights,
        gaze: &GazeKinematicsStep,
        time_secs: f32,
    ) -> Self {
        let smile = 0.5 * (bs.get("mouthSmileLeft") + bs.get("mouthSmileRight"));
        let brow_raise = bs
            .get("browInnerUp")
            .max(0.5 * (bs.get("browOuterUpLeft") + bs.get("browOuterUpRight")));
        let brow_furrow = 0.5 * (bs.get("browDownLeft") + bs.get("browDownRight"));
        let blink_l = bs.get("eyeBlinkLeft").max(gaze.blink_weight);
        let blink_r = bs.get("eyeBlinkRight").max(gaze.blink_weight);
        Self {
            pitch_deg: head_pitch_deg,
            yaw_deg: head_yaw_deg,
            roll_deg: head_roll_deg,
            jaw_open: bs.get("jawOpen"),
            smile,
            lip_round: bs.get("mouthPucker").max(bs.get("mouthFunnel") * 0.8),
            lip_wide: 0.5 * (bs.get("mouthStretchLeft") + bs.get("mouthStretchRight")),
            brow_raise,
            brow_furrow,
            blink_left: blink_l,
            blink_right: blink_r,
            gaze_x: (gaze.eye_yaw_deg / 18.0).clamp(-1.0, 1.0),
            gaze_y: (gaze.eye_pitch_deg / 14.0).clamp(-1.0, 1.0),
            breath: (time_secs * 1.50).sin(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExpressionStateSpec {
    pub id: String,
    pub file: String,
    pub mouth_y: f32,
    pub mouth_half_w: f32,
    #[serde(default)]
    pub base_smile: f32,
    #[serde(default)]
    pub base_brow_raise: f32,
    #[serde(default)]
    pub base_brow_furrow: f32,
    #[serde(default)]
    pub base_jaw_open: f32,
}

#[derive(Debug, Clone)]
struct LoadedExpressionState {
    spec: ExpressionStateSpec,
    rgba: Vec<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PortraitLandmarks {
    pub left_eye: [f32; 2],
    pub right_eye: [f32; 2],
    pub eye_rx: f32,
    pub eye_ry: f32,
    pub left_brow: [f32; 2],
    pub right_brow: [f32; 2],
    pub nose_tip: [f32; 2],
    pub mouth_left: [f32; 2],
    pub mouth_right: [f32; 2],
    pub mouth_center: [f32; 2],
    pub head_center: [f32; 2],
    pub head_rx: f32,
    pub head_ry: f32,
    pub chin_y: f32,
    pub shoulder_y: f32,
    #[serde(default)]
    pub expression_states: Vec<ExpressionStateSpec>,
}

impl Default for PortraitLandmarks {
    fn default() -> Self {
        Self {
            left_eye: [0.425, 0.405],
            right_eye: [0.575, 0.405],
            eye_rx: 0.044,
            eye_ry: 0.020,
            left_brow: [0.422, 0.348],
            right_brow: [0.578, 0.348],
            nose_tip: [0.500, 0.495],
            mouth_left: [0.432, 0.566],
            mouth_right: [0.568, 0.566],
            mouth_center: [0.500, 0.566],
            head_center: [0.500, 0.430],
            head_rx: 0.215,
            head_ry: 0.255,
            chin_y: 0.655,
            shoulder_y: 0.805,
            expression_states: Vec::new(),
        }
    }
}

impl PortraitLandmarks {
    pub fn sanitize(&mut self) {
        let cf = |v: f32, lo: f32, hi: f32, def: f32| {
            if v.is_finite() {
                v.clamp(lo, hi)
            } else {
                def
            }
        };
        let d = Self::default();
        self.left_eye[0] = cf(self.left_eye[0], 0.15, 0.55, d.left_eye[0]);
        self.left_eye[1] = cf(self.left_eye[1], 0.15, 0.65, d.left_eye[1]);
        self.right_eye[0] = cf(self.right_eye[0], 0.45, 0.85, d.right_eye[0]);
        self.right_eye[1] = cf(self.right_eye[1], 0.15, 0.65, d.right_eye[1]);
        self.eye_rx = cf(self.eye_rx, 0.02, 0.10, d.eye_rx);
        self.eye_ry = cf(self.eye_ry, 0.01, 0.05, d.eye_ry);
        self.mouth_center[0] = cf(self.mouth_center[0], 0.25, 0.75, d.mouth_center[0]);
        self.mouth_center[1] = cf(self.mouth_center[1], 0.35, 0.80, d.mouth_center[1]);
        self.head_rx = cf(self.head_rx, 0.10, 0.42, d.head_rx);
        self.head_ry = cf(self.head_ry, 0.12, 0.46, d.head_ry);
    }
}

#[inline]
fn smootherstep(e0: f32, e1: f32, x: f32) -> f32 {
    let span = e1 - e0;
    if span.abs() < 1e-6 {
        return if x >= e0 { 1.0 } else { 0.0 };
    }
    let t = ((x - e0) / span).clamp(0.0, 1.0);
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

#[inline]
fn sample_bilinear_rgba(src: &[u8], w: u32, h: u32, u: f32, v: f32) -> [f32; 3] {
    let max_x = w.saturating_sub(1);
    let max_y = h.saturating_sub(1);
    let x = (u.clamp(0.0, 1.0) * max_x as f32).clamp(0.0, max_x as f32);
    let y = (v.clamp(0.0, 1.0) * max_y as f32).clamp(0.0, max_y as f32);
    let x0 = x.floor() as usize;
    let y0 = y.floor() as usize;
    let x1 = (x0 + 1).min(max_x as usize);
    let y1 = (y0 + 1).min(max_y as usize);
    let fx = x - x0 as f32;
    let fy = y - y0 as f32;
    let iw = w as usize;
    let idx = |xx: usize, yy: usize| (yy * iw + xx) * 4;
    let i00 = idx(x0, y0);
    let i10 = idx(x1, y0);
    let i01 = idx(x0, y1);
    let i11 = idx(x1, y1);
    let w00 = (1.0 - fx) * (1.0 - fy);
    let w10 = fx * (1.0 - fy);
    let w01 = (1.0 - fx) * fy;
    let w11 = fx * fy;
    [
        src[i00] as f32 * w00
            + src[i10] as f32 * w10
            + src[i01] as f32 * w01
            + src[i11] as f32 * w11,
        src[i00 + 1] as f32 * w00
            + src[i10 + 1] as f32 * w10
            + src[i01 + 1] as f32 * w01
            + src[i11 + 1] as f32 * w11,
        src[i00 + 2] as f32 * w00
            + src[i10 + 2] as f32 * w10
            + src[i01 + 2] as f32 * w01
            + src[i11 + 2] as f32 * w11,
    ]
}

fn load_resized_rgba(path: &Path, target_w: u32, target_h: u32) -> Result<Vec<u8>, String> {
    let mut reader = image::ImageReader::open(path)
        .map_err(|e| format!("failed opening frame '{}': {e}", path.display()))?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(192 * 1024 * 1024);
    reader.limits(limits);
    let decoded = reader
        .decode()
        .map_err(|e| format!("failed decoding frame '{}': {e}", path.display()))?;
    let resized = if decoded.width() != target_w || decoded.height() != target_h {
        decoded.resize_exact(target_w, target_h, image::imageops::FilterType::Triangle)
    } else {
        decoded
    };
    Ok(resized.into_rgba8().into_raw())
}

#[derive(Debug, Clone)]
pub struct PhotorealPersonaRig {
    pub width: u32,
    pub height: u32,
    pub label: String,
    pub src_rgba: Vec<u8>,
    pub landmarks: PortraitLandmarks,
    expr_states: Vec<LoadedExpressionState>,
    closed_state_idx: Option<usize>,
    state_weights: Vec<f32>,
    weights_initialized: bool,
    grid_uv: Vec<[f32; 2]>,
    row_out: Vec<u8>,
}

impl PhotorealPersonaRig {
    pub fn from_image_path(path: &Path, label: &str) -> Result<Self, String> {
        let mut reader = image::ImageReader::open(path)
            .map_err(|e| format!("failed opening portrait '{}': {e}", path.display()))?;
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(8192);
        limits.max_image_height = Some(8192);
        limits.max_alloc = Some(192 * 1024 * 1024);
        reader.limits(limits);
        let decoded = reader
            .decode()
            .map_err(|e| format!("failed decoding portrait '{}': {e}", path.display()))?;

        let target_max = 576u32;
        let img = if decoded.width() > target_max || decoded.height() > target_max {
            decoded.resize(target_max, target_max, image::imageops::FilterType::Triangle)
        } else {
            decoded
        };
        let rgba = img.into_rgba8();
        let (width, height) = rgba.dimensions();
        let src_rgba = rgba.into_raw();

        let meta_path = path.with_extension("meta.json");
        let mut landmarks = if meta_path.is_file() {
            fs::read_to_string(&meta_path)
                .ok()
                .and_then(|s| {
                    serde_json::from_str::<PortraitLandmarks>(
                        s.strip_prefix('\u{feff}').unwrap_or(&s),
                    )
                    .ok()
                })
                .unwrap_or_default()
        } else {
            PortraitLandmarks::default()
        };
        landmarks.sanitize();

        let mut expr_states: Vec<LoadedExpressionState> = Vec::new();
        let mut closed_state_idx = None;
        if let Some(parent_dir) = path.parent() {
            for spec in &landmarks.expression_states {
                if spec.file.contains("..")
                    || spec.file.starts_with('/')
                    || spec.file.starts_with('\\')
                {
                    continue;
                }
                let st_path = parent_dir.join(&spec.file);
                if st_path.is_file() {
                    if let Ok(buf) = load_resized_rgba(&st_path, width, height) {
                        if spec.id.eq_ignore_ascii_case("closed") {
                            closed_state_idx = Some(expr_states.len());
                        }
                        expr_states.push(LoadedExpressionState {
                            spec: spec.clone(),
                            rgba: buf,
                        });
                    }
                }
            }
        }
        let state_weights = vec![0.0; expr_states.len()];

        Ok(Self {
            width,
            height,
            label: label.to_string(),
            src_rgba,
            landmarks,
            expr_states,
            closed_state_idx,
            state_weights,
            weights_initialized: false,
            grid_uv: vec![[0.0, 0.0]; (GRID_N + 1) * (GRID_N + 1)],
            row_out: vec![0u8; (width * height * 4) as usize],
        })
    }

    pub fn from_bgra_capture(
        bgra: &[u8],
        width: u32,
        height: u32,
        bbox: Option<[i32; 4]>,
    ) -> Result<Self, String> {
        if width < 32 || height < 32 || bgra.len() < (width as usize) * (height as usize) * 4 {
            return Err("Invalid BGRA frame for Official Virtual ID capture".to_string());
        }
        // Frame centered portrait square around detected face (with generous shoulder/hair margin)
        let (x0, y0, side) = if let Some([bx, by, bw, bh]) = bbox {
            let cx = bx + bw / 2;
            let cy = by + (bh * 45) / 100;
            let half = ((bw.max(bh) as f32) * 1.15) as i32;
            let s = (half * 2).clamp(96, width.min(height) as i32);
            let sx = (cx - s / 2).clamp(0, (width as i32) - s);
            let sy = (cy - (s * 44) / 100).clamp(0, (height as i32) - s);
            (sx as u32, sy as u32, s as u32)
        } else {
            let s = width.min(height);
            ((width - s) / 2, (height - s) / 2, s)
        };

        let dst = 448u32;
        let mut rgba = vec![0u8; (dst * dst * 4) as usize];
        for dy in 0..dst {
            let sy = (y0 + (dy * side) / dst).min(height - 1) as usize;
            for dx in 0..dst {
                let sx = (x0 + (dx * side) / dst).min(width - 1) as usize;
                let si = (sy * (width as usize) + sx) * 4;
                let di = ((dy * dst + dx) * 4) as usize;
                rgba[di] = bgra[si + 2];
                rgba[di + 1] = bgra[si + 1];
                rgba[di + 2] = bgra[si];
                rgba[di + 3] = 255;
            }
        }

        Ok(Self {
            width: dst,
            height: dst,
            label: "Official Virtual ID (Captured Live)".to_string(),
            src_rgba: rgba,
            landmarks: PortraitLandmarks::default(),
            expr_states: Vec::new(),
            closed_state_idx: None,
            state_weights: Vec::new(),
            weights_initialized: false,
            grid_uv: vec![[0.0, 0.0]; (GRID_N + 1) * (GRID_N + 1)],
            row_out: vec![0u8; (dst * dst * 4) as usize],
        })
    }

    pub fn from_synthetic_studio(width: u32, height: u32) -> Self {
        let mut src = vec![0u8; (width * height * 4) as usize];
        for y in 0..height {
            for x in 0..width {
                let i = ((y * width + x) * 4) as usize;
                let u = x as f32 / width.max(1) as f32;
                let v = y as f32 / height.max(1) as f32;
                let d_face = ((u - 0.5) / 0.21).powi(2) + ((v - 0.43) / 0.25).powi(2);
                let (r, g, b) = if d_face < 1.0 {
                    let sh = (1.0 - d_face * 0.32).clamp(0.65, 1.0);
                    (
                        (212.0 * sh) as u8,
                        (172.0 * sh) as u8,
                        (148.0 * sh) as u8,
                    )
                } else {
                    (24u8, 34u8, 48u8)
                };
                src[i] = r;
                src[i + 1] = g;
                src[i + 2] = b;
                src[i + 3] = 255;
            }
        }
        Self {
            width,
            height,
            label: "Calibration Portrait".to_string(),
            src_rgba: src,
            landmarks: PortraitLandmarks::default(),
            expr_states: Vec::new(),
            closed_state_idx: None,
            state_weights: Vec::new(),
            weights_initialized: false,
            grid_uv: vec![[0.0, 0.0]; (GRID_N + 1) * (GRID_N + 1)],
            row_out: vec![0u8; (width * height * 4) as usize],
        }
    }

    fn compute_target_state_id(&self, params: &PhotorealFrameDrive) -> &'static str {
        if (params.blink_left - params.blink_right).abs() > 0.35 {
            return "wink";
        }
        if params.jaw_open > 0.26 {
            let has = |id: &str| self.expr_states.iter().any(|s| s.spec.id == id);
            if params.lip_round > 0.35 && has("viseme_oo") {
                return "viseme_oo";
            }
            if (params.lip_wide > 0.32 || params.smile > 0.45) && has("viseme_ee") {
                return "viseme_ee";
            }
            if has("viseme_ah") {
                return "viseme_ah";
            }
        }
        if params.brow_raise > 0.58 || (params.brow_raise > 0.40 && params.jaw_open > 0.25) {
            return "surprised";
        }
        if params.smile > 0.36 {
            return "happy";
        }
        if params.brow_raise > 0.22 && params.brow_furrow > 0.18 {
            return "skeptical";
        }
        if params.brow_furrow > 0.30 && params.smile < 0.18 {
            return "stern";
        }
        if params.brow_raise > 0.24 {
            return "curious";
        }
        if params.smile < 0.10 && params.brow_raise < 0.15 && params.brow_furrow < 0.15 {
            return "neutral";
        }
        "warm"
    }

    fn update_and_select_top2(&mut self, params: &PhotorealFrameDrive) -> Option<Top2Blend> {
        if self.expr_states.is_empty() {
            return None;
        }
        let target_id = self.compute_target_state_id(params);
        let target_idx = self
            .expr_states
            .iter()
            .position(|s| s.spec.id == target_id)
            .filter(|&i| Some(i) != self.closed_state_idx)
            .or_else(|| {
                self.expr_states
                    .iter()
                    .position(|s| s.spec.id == "warm")
                    .filter(|&i| Some(i) != self.closed_state_idx)
            })
            .or_else(|| (0..self.expr_states.len()).find(|&i| Some(i) != self.closed_state_idx))?;

        let alpha = if self.weights_initialized { 0.18f32 } else { 1.0f32 };
        self.weights_initialized = true;
        for (i, w) in self.state_weights.iter_mut().enumerate() {
            if Some(i) == self.closed_state_idx {
                *w = 0.0;
                continue;
            }
            let tgt = if i == target_idx { 1.0 } else { 0.0 };
            *w += (tgt - *w) * alpha;
        }

        let mut ranked: Vec<(usize, f32)> = self
            .state_weights
            .iter()
            .copied()
            .enumerate()
            .filter(|(i, w)| Some(*i) != self.closed_state_idx && *w > 0.01)
            .collect();
        ranked.sort_by(|a, b| b.1.total_cmp(&a.1));
        if ranked.is_empty() {
            return Some((target_idx, 1.0, None));
        }
        let (a_idx, a_raw) = ranked[0];
        if ranked.len() >= 2 && ranked[1].1 > 0.025 {
            let (b_idx, b_raw) = ranked[1];
            let sum = (a_raw + b_raw).max(1e-5);
            Some((a_idx, a_raw / sum, Some((b_idx, b_raw / sum))))
        } else {
            Some((a_idx, 1.0, None))
        }
    }

    pub fn synthesize_frame_rgba(&mut self, params: &PhotorealFrameDrive) -> (u32, u32, &[u8]) {
        let top2 = self.update_and_select_top2(params);
        let lm = &self.landmarks;
        let w = self.width;
        let h = self.height;

        let (base_smile, base_brow_r, base_brow_f, base_jaw, eff_mouth_y, eff_mouth_hw) =
            if let Some((a_idx, w_a, b_opt)) = top2 {
                let sa = &self.expr_states[a_idx].spec;
                if let Some((b_idx, w_b)) = b_opt {
                    let sb = &self.expr_states[b_idx].spec;
                    (
                        sa.base_smile * w_a + sb.base_smile * w_b,
                        sa.base_brow_raise * w_a + sb.base_brow_raise * w_b,
                        sa.base_brow_furrow * w_a + sb.base_brow_furrow * w_b,
                        sa.base_jaw_open * w_a + sb.base_jaw_open * w_b,
                        sa.mouth_y * w_a + sb.mouth_y * w_b,
                        sa.mouth_half_w * w_a + sb.mouth_half_w * w_b,
                    )
                } else {
                    (
                        sa.base_smile,
                        sa.base_brow_raise,
                        sa.base_brow_furrow,
                        sa.base_jaw_open,
                        sa.mouth_y,
                        sa.mouth_half_w,
                    )
                }
            } else {
                (
                    0.0,
                    0.0,
                    0.0,
                    0.0,
                    lm.mouth_center[1],
                    ((lm.mouth_right[0] - lm.mouth_left[0]).abs() * 0.5).max(0.045),
                )
            };

        let yaw = params.yaw_deg.clamp(-22.0, 22.0).to_radians();
        let pitch = params.pitch_deg.clamp(-16.0, 16.0).to_radians();
        let roll = params.roll_deg.clamp(-14.0, 14.0).to_radians();
        let (sr, cr) = roll.sin_cos();
        let breath = params.breath.clamp(-1.0, 1.0);
        let jaw = (params.jaw_open.clamp(0.0, 1.0) - base_jaw * 0.35).max(0.0);
        let smile_res = (params.smile.clamp(0.0, 1.0) - base_smile).clamp(-0.45, 0.75);
        let lip_round = params.lip_round.clamp(0.0, 1.0);
        let lip_wide = params.lip_wide.clamp(0.0, 1.0);
        let brow_r_res = (params.brow_raise.clamp(0.0, 1.0) - base_brow_r).clamp(-0.45, 0.75);
        let brow_f_res = (params.brow_furrow.clamp(0.0, 1.0) - base_brow_f).clamp(-0.45, 0.75);
        let blink_l = params.blink_left.clamp(0.0, 1.0);
        let blink_r = params.blink_right.clamp(0.0, 1.0);
        let gaze_x = params.gaze_x.clamp(-1.0, 1.0);
        let gaze_y = params.gaze_y.clamp(-1.0, 1.0);

        let mc = [lm.mouth_center[0], eff_mouth_y];
        let mw_half = eff_mouth_hw.max(0.045);

        let stride_g = GRID_N + 1;
        for gy in 0..=GRID_N {
            let v = gy as f32 / GRID_N as f32;
            for gx in 0..=GRID_N {
                let u = gx as f32 / GRID_N as f32;
                let mut su = u;
                let mut sv = v;

                let hx = (u - lm.head_center[0]) / (lm.head_rx * 1.48);
                let hy = (v - lm.head_center[1]) / (lm.head_ry * 1.45);
                let r_head = (hx * hx + hy * hy).sqrt();
                let head_w = 1.0 - smootherstep(0.55, 1.28, r_head);
                let torso_w = smootherstep(lm.chin_y - 0.08, lm.shoulder_y + 0.08, v)
                    * (1.0 - smootherstep(0.28, 0.52, (u - lm.head_center[0]).abs()));

                let z_rel = (1.0 - (hx * hx + hy * hy).min(1.0)).sqrt();
                let px = u - lm.head_center[0];
                let py = v - lm.head_center[1];
                let rot_x = px * cr + py * sr - px;
                let rot_y = -px * sr + py * cr - py;
                su += (-yaw * (0.040 + 0.036 * z_rel) + rot_x) * head_w;
                sv += (-pitch * (0.032 + 0.028 * z_rel) + rot_y) * head_w;

                sv -= breath * 0.0042 * torso_w;
                su += (u - lm.head_center[0]) * (-breath * 0.008 * torso_w);

                for (brow_pt, sign_x) in [(lm.left_brow, 1.0f32), (lm.right_brow, -1.0f32)] {
                    let bdx = (u - brow_pt[0]) / 0.068;
                    let bdy = (v - brow_pt[1]) / 0.042;
                    let bw = (-(bdx * bdx + bdy * bdy)).exp();
                    sv += (brow_r_res * 0.011 - brow_f_res * 0.008) * bw;
                    su += sign_x * brow_f_res * 0.004 * bw;
                }

                if jaw > 0.005 {
                    let jdx = (u - mc[0]) / (lm.head_rx * 0.92);
                    let jdy = (v - (mc[1] + 0.038)) / 0.095;
                    let jw = (-(jdx * jdx + jdy * jdy)).exp()
                        * smootherstep(mc[1] - 0.006, mc[1] + 0.024, v);
                    sv -= jaw * 0.026 * jw;
                }

                let mdx = (u - mc[0]) / (mw_half * 1.38);
                let mdy = (v - mc[1]) / 0.048;
                let mouth_env = (-(mdx * mdx + mdy * mdy)).exp();
                let corner_stretch =
                    (smile_res * 0.50 + lip_wide * 0.65 - lip_round * 0.58) * 0.021;
                let corner_x = (u - mc[0]) / (mw_half * 1.55);
                su -= corner_x * corner_stretch * mouth_env;
                let lift_c = ((u - mc[0]).abs() / mw_half).clamp(0.0, 1.3);
                sv += smile_res * 0.010 * lift_c * mouth_env;

                for eye_pt in [lm.left_eye, lm.right_eye] {
                    let cdx = (u - eye_pt[0]) / 0.075;
                    let cdy = (v - (eye_pt[1] + 0.095)) / 0.055;
                    let cw = (-(cdx * cdx + cdy * cdy)).exp();
                    sv += smile_res * 0.005 * cw;
                }

                self.grid_uv[gy * stride_g + gx] = [su.clamp(0.0, 1.0), sv.clamp(0.0, 1.0)];
            }
        }

        let iw = w as usize;
        let ih = h as usize;
        let eye_rx = lm.eye_rx;
        let eye_ry = lm.eye_ry;
        let feat_dx = yaw * 0.076;
        let feat_dy = pitch * 0.060;
        let eye_l = [lm.left_eye[0] + feat_dx, lm.left_eye[1] + feat_dy];
        let eye_r = [lm.right_eye[0] + feat_dx, lm.right_eye[1] + feat_dy];
        let mc_d = [mc[0] + feat_dx, mc[1] + feat_dy + jaw * 0.015];
        let mw_cur = (mw_half
            * (1.0 + smile_res * 0.10 + lip_wide * 0.16 - lip_round * 0.22)
            * 0.86)
            .max(0.025);
        let closed_lip_source =
            (1.0 - smootherstep(0.35, 0.60, base_smile)) * (1.0 - smootherstep(0.15, 0.38, base_jaw));
        let mh_open = jaw * 0.016 * closed_lip_source * (1.0 - lip_round * 0.15).max(0.5);

        let inv_w = 1.0 / (w.saturating_sub(1).max(1)) as f32;
        let inv_h = 1.0 / (h.saturating_sub(1).max(1)) as f32;

        let closed_buf_opt = self
            .closed_state_idx
            .and_then(|ci| self.expr_states.get(ci))
            .map(|s| s.rgba.as_slice());

        let (src_a, dy_a, b_info) = if let Some((a_idx, _w_a, b_opt)) = top2 {
            let sa = &self.expr_states[a_idx];
            let dy_a = sa.spec.mouth_y - eff_mouth_y;
            let b = b_opt.map(|(b_idx, w_b)| {
                let sb = &self.expr_states[b_idx];
                (sb.rgba.as_slice(), sb.spec.mouth_y - eff_mouth_y, w_b)
            });
            (sa.rgba.as_slice(), dy_a, b)
        } else {
            (self.src_rgba.as_slice(), 0.0, None)
        };

        let sample_fused = |su: f32, sv: f32, u: f32, v: f32| -> [f32; 3] {
            let lower_w = smootherstep(0.47, 0.56, v) * (1.0 - smootherstep(0.65, 0.72, v));
            let a = sample_bilinear_rgba(src_a, w, h, su, (sv + dy_a * lower_w).clamp(0.0, 1.0));
            if let Some((src_b, dy_b, w_b)) = b_info {
                let fdx = (u - lm.head_center[0]) / (lm.head_rx * 1.15);
                let fdy = (v - lm.head_center[1]) / (lm.head_ry * 1.15);
                let oval = 1.0 - smootherstep(0.55, 1.25, (fdx * fdx + fdy * fdy).sqrt());
                let wb_eff = w_b * (0.28 + 0.72 * oval);
                let wa_eff = 1.0 - wb_eff;
                let b =
                    sample_bilinear_rgba(src_b, w, h, su, (sv + dy_b * lower_w).clamp(0.0, 1.0));
                [
                    a[0] * wa_eff + b[0] * wb_eff,
                    a[1] * wa_eff + b[1] * wb_eff,
                    a[2] * wa_eff + b[2] * wb_eff,
                ]
            } else {
                a
            }
        };

        let wink_active = top2.is_some_and(|(ai, _, _)| self.expr_states[ai].spec.id == "wink");

        for y in 0..ih {
            let v = y as f32 * inv_h;
            let fgy = v * GRID_N as f32;
            let gy0 = (fgy.floor() as usize).min(GRID_N - 1);
            let ty = fgy - gy0 as f32;
            let row0 = gy0 * stride_g;
            let row1 = row0 + stride_g;

            for x in 0..iw {
                let u = x as f32 * inv_w;
                let fgx = u * GRID_N as f32;
                let gx0 = (fgx.floor() as usize).min(GRID_N - 1);
                let tx = fgx - gx0 as f32;

                let uv00 = self.grid_uv[row0 + gx0];
                let uv10 = self.grid_uv[row0 + gx0 + 1];
                let uv01 = self.grid_uv[row1 + gx0];
                let uv11 = self.grid_uv[row1 + gx0 + 1];

                let w00 = (1.0 - tx) * (1.0 - ty);
                let w10 = tx * (1.0 - ty);
                let w01 = (1.0 - tx) * ty;
                let w11 = tx * ty;
                let mut su = uv00[0] * w00 + uv10[0] * w10 + uv01[0] * w01 + uv11[0] * w11;
                let mut sv = uv00[1] * w00 + uv10[1] * w10 + uv01[1] * w01 + uv11[1] * w11;

                let dx_m = (u - mc_d[0]) / mw_cur;
                let dy_m = v - mc_d[1];
                let mut parted_ell: Option<(f32, f32)> = None;
                if mh_open > 0.0012 && dx_m.abs() < 1.05 && dy_m.abs() < 0.065 {
                    let norm_y = dy_m / mh_open.max(1e-4);
                    let r2 = dx_m * dx_m + norm_y * norm_y;
                    if r2 < 1.0 {
                        let ell = (1.0 - r2).max(0.0);
                        sv -= norm_y * mh_open * 0.22 * ell;
                        parted_ell = Some((ell, norm_y));
                    }
                }

                let mut rgb = sample_fused(su, sv, u, v);

                if let Some((ell, norm_y)) = parted_ell {
                    let inner_m = (ell.powf(1.35) * 0.82 * closed_lip_source).clamp(0.0, 0.82);
                    let teeth_vis = smootherstep(0.012, 0.020, mh_open);
                    let teeth_h = (1.0 - smootherstep(-0.78, -0.10, norm_y).abs())
                        * smootherstep(-0.85, -0.45, norm_y)
                        * (1.0 - smootherstep(-0.20, 0.15, norm_y))
                        * (1.0 - dx_m * dx_m).max(0.0)
                        * teeth_vis
                        * 0.55;
                    let tongue_h = smootherstep(0.18, 0.72, norm_y)
                        * (1.0 - dx_m * dx_m).max(0.0)
                        * 0.35;
                    let cav_r = 48.0 + teeth_h * 116.0 + tongue_h * 56.0;
                    let cav_g = 22.0 + teeth_h * 106.0 + tongue_h * 25.0;
                    let cav_b = 24.0 + teeth_h * 98.0 + tongue_h * 27.0;
                    rgb[0] = rgb[0] * (1.0 - inner_m) + cav_r * inner_m;
                    rgb[1] = rgb[1] * (1.0 - inner_m) + cav_g * inner_m;
                    rgb[2] = rgb[2] * (1.0 - inner_m) + cav_b * inner_m;
                }

                for (eye_idx, (eye_d, blink)) in
                    [(eye_l, blink_l), (eye_r, blink_r)].into_iter().enumerate()
                {
                    let ex = (u - eye_d[0]) / eye_rx;
                    let ey = (v - eye_d[1]) / eye_ry;
                    let er2 = ex * ex + ey * ey;
                    let skip_eye_warp = wink_active && eye_idx == 0;

                    if !skip_eye_warp && er2 < 1.35 {
                        let eye_m = 1.0 - smootherstep(0.68, 1.08, er2.sqrt());
                        if eye_m > 0.01 && (gaze_x.abs() > 0.01 || gaze_y.abs() > 0.01) {
                            su -= gaze_x * 0.0072 * eye_m;
                            sv += gaze_y * 0.0042 * eye_m;
                            rgb = sample_fused(su, sv, u, v);
                            let orig_eye = sample_fused(u - feat_dx, v - feat_dy, u, v);
                            let orig_lum = 0.299 * orig_eye[0]
                                + 0.587 * orig_eye[1]
                                + 0.114 * orig_eye[2];
                            let spec_keep =
                                smootherstep(195.0, 242.0, orig_lum) * eye_m * (1.0 - blink);
                            rgb[0] = rgb[0] * (1.0 - spec_keep) + orig_eye[0] * spec_keep;
                            rgb[1] = rgb[1] * (1.0 - spec_keep) + orig_eye[1] * spec_keep;
                            rgb[2] = rgb[2] * (1.0 - spec_keep) + orig_eye[2] * spec_keep;
                        }
                    }

                    if !skip_eye_warp && blink > 0.015 {
                        if let Some(closed_rgba) = closed_buf_opt {
                            let lx = (u - eye_d[0]) / (eye_rx * 1.18);
                            let ly = (v - eye_d[1]) / (eye_ry * 1.48);
                            let lid_oval = 1.0 - smootherstep(0.55, 1.08, (lx * lx + ly * ly).sqrt());
                            let b_w = smootherstep(0.04, 0.86, blink) * lid_oval;
                            if b_w > 0.005 {
                                let closed_rgb = sample_bilinear_rgba(
                                    closed_rgba,
                                    w,
                                    h,
                                    (u - feat_dx).clamp(0.0, 1.0),
                                    (v - feat_dy).clamp(0.0, 1.0),
                                );
                                rgb[0] = rgb[0] * (1.0 - b_w) + closed_rgb[0] * b_w;
                                rgb[1] = rgb[1] * (1.0 - b_w) + closed_rgb[1] * b_w;
                                rgb[2] = rgb[2] * (1.0 - b_w) + closed_rgb[2] * b_w;
                            }
                        } else if ex.abs() < 1.08 {
                            let h_edge = (1.0 - (ex * ex * 0.86).min(1.0)).sqrt();
                            let y_crease = eye_d[1] - eye_ry * 1.38;
                            let y_lash_open = eye_d[1] - eye_ry * 0.88 * h_edge;
                            let y_bot = eye_d[1] + eye_ry * 0.86 * h_edge;
                            let y_close = y_lash_open + (y_bot - y_lash_open) * (0.96 * blink);
                            if v >= y_crease && v <= y_close + 0.004 {
                                let lid_band = (1.0 - smootherstep(0.82, 1.08, ex.abs()))
                                    * (1.0 - smootherstep(y_close - 0.002, y_close + 0.004, v));
                                if lid_band > 0.005 {
                                    let t_lid = ((v - y_crease) / (y_close - y_crease).max(1e-4))
                                        .clamp(0.0, 1.0);
                                    let lid_sv =
                                        (y_crease - feat_dy) + t_lid * (y_lash_open - y_crease);
                                    let lid_rgb = sample_fused(
                                        (u - feat_dx).clamp(0.0, 1.0),
                                        lid_sv.clamp(0.0, 1.0),
                                        u,
                                        v,
                                    );
                                    let meet =
                                        (-(((v - y_close) / 0.0028).powi(2))).exp() * blink * 0.38;
                                    let sh = 1.0 - meet;
                                    rgb[0] = rgb[0] * (1.0 - lid_band) + lid_rgb[0] * sh * lid_band;
                                    rgb[1] = rgb[1] * (1.0 - lid_band) + lid_rgb[1] * sh * lid_band;
                                    rgb[2] = rgb[2] * (1.0 - lid_band) + lid_rgb[2] * sh * lid_band;
                                }
                            }
                        }
                    }
                }

                let oi = (y * iw + x) * 4;
                self.row_out[oi] = rgb[0].clamp(0.0, 255.0) as u8;
                self.row_out[oi + 1] = rgb[1].clamp(0.0, 255.0) as u8;
                self.row_out[oi + 2] = rgb[2].clamp(0.0, 255.0) as u8;
                self.row_out[oi + 3] = 255;
            }
        }
        (self.width, self.height, &self.row_out)
    }
}
