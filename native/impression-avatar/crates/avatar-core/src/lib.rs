//! ImpressionCore Native Avatar Core:
//! - Canonical ARKit-52 blendshape rig + Candide-3 6-AU & 15-viseme mapping
//! - Biological `TrueGazeSolver` (HCEP / SkyrimTrueGaze VOR + ballistic saccades, Law 8 neutral)
//! - Dual Avatar & Dual Window state machine + 10 Laws `SAFE_LLM_NEXUS_COMMANDS` guard

use std::f32::consts::PI;

pub const ARKIT_52_COUNT: usize = 52;

pub const ARKIT_52_NAMES: [&str; ARKIT_52_COUNT] = [
    "browDownLeft",
    "browDownRight",
    "browInnerUp",
    "browOuterUpLeft",
    "browOuterUpRight",
    "cheekPuff",
    "cheekSquintLeft",
    "cheekSquintRight",
    "eyeBlinkLeft",
    "eyeBlinkRight",
    "eyeLookDownLeft",
    "eyeLookDownRight",
    "eyeLookInLeft",
    "eyeLookInRight",
    "eyeLookOutLeft",
    "eyeLookOutRight",
    "eyeLookUpLeft",
    "eyeLookUpRight",
    "eyeSquintLeft",
    "eyeSquintRight",
    "eyeWideLeft",
    "eyeWideRight",
    "jawForward",
    "jawLeft",
    "jawOpen",
    "jawRight",
    "mouthClose",
    "mouthDimpleLeft",
    "mouthDimpleRight",
    "mouthFrownLeft",
    "mouthFrownRight",
    "mouthFunnel",
    "mouthLeft",
    "mouthLowerDownLeft",
    "mouthLowerDownRight",
    "mouthPressLeft",
    "mouthPressRight",
    "mouthPucker",
    "mouthRight",
    "mouthRollLower",
    "mouthRollUpper",
    "mouthShrugLower",
    "mouthShrugUpper",
    "mouthSmileLeft",
    "mouthSmileRight",
    "mouthStretchLeft",
    "mouthStretchRight",
    "mouthUpperUpLeft",
    "mouthUpperUpRight",
    "noseSneerLeft",
    "noseSneerRight",
    "tongueOut",
];

pub const SAFE_LLM_NEXUS_COMMANDS: [&str; 13] = [
    "LOG",
    "TEACHER-GUIDANCE",
    "MEMORY-SEARCH",
    "MEMORY-RECALL",
    "MEMORY-SUMMARY",
    "SET-TEMP",
    "GENERATE-IMAGE",
    "DICT-LOOKUP",
    "DICT-DEF",
    "SYS-STAT",
    "CONTEXT-SEARCH",
    "CONTEXT-STATS",
    "CONTEXT-LIST",
];

#[inline]
pub fn clamp01(v: f32) -> f32 {
    v.clamp(0.0, 1.0)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AvatarRenderMode {
    /// Mode A: Stylized / VRM / glTF 3D Digital Twin (60 FPS, 52 blendshapes + 20-joint skeleton)
    Twin3DVrm,
    /// Mode B: Multi-Angle UV-Textured Official Virtual ID Likeness Mesh (0 diffusion VRAM, 60 FPS)
    PhotorealUvLikeness,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowDisplayMode {
    /// Standard desktop studio window (Avatar viewport + compact telemetry/chat/Virtual ID dock)
    DesktopStudio,
    /// Borderless transparent desktop companion overlay floating cleanly on the Windows desktop
    TransparentCompanionOverlay,
}

impl WindowDisplayMode {
    pub fn toggle(self) -> Self {
        match self {
            Self::DesktopStudio => Self::TransparentCompanionOverlay,
            Self::TransparentCompanionOverlay => Self::DesktopStudio,
        }
    }
}

/// Law-8-compliant cognitive attention states (strictly zero pseudo-diagnostic `DECEPTIVE` state).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CognitiveGazeState {
    Attentive,
    Listening,
    Thinking,
    Reflective,
    Speaking,
    Distracted,
}

impl CognitiveGazeState {
    pub fn from_label_law8(label: &str) -> Result<Self, &'static str> {
        let upper = label.trim().to_ascii_uppercase();
        if upper.contains("DECEPTIVE") || upper.contains("DECEPTION") {
            return Err("Law 8 violation: pseudo-diagnostic DECEPTIVE state is prohibited");
        }
        Ok(match upper.as_str() {
            "LISTENING" => Self::Listening,
            "THINKING" | "REMEMBERING" => Self::Thinking,
            "REFLECTIVE" => Self::Reflective,
            "SPEAKING" => Self::Speaking,
            "DISTRACTED" => Self::Distracted,
            _ => Self::Attentive,
        })
    }
}

#[derive(Clone, Debug)]
pub struct ArkIt52Weights {
    pub weights: [f32; ARKIT_52_COUNT],
}

impl Default for ArkIt52Weights {
    fn default() -> Self {
        Self {
            weights: [0.0; ARKIT_52_COUNT],
        }
    }
}

impl ArkIt52Weights {
    pub fn index_of(name: &str) -> Option<usize> {
        ARKIT_52_NAMES.iter().position(|n| *n == name)
    }

    pub fn index_of_fuzzy(raw: &str) -> Option<usize> {
        if let Some(exact) = Self::index_of(raw) {
            return Some(exact);
        }
        let norm = |s: &str| -> String {
            let mut clean: String = s
                .chars()
                .filter(|c| c.is_ascii_alphanumeric())
                .map(|c| c.to_ascii_lowercase())
                .collect();
            if clean.ends_with('l')
                && (s.ends_with("_L") || s.ends_with("_l") || s.ends_with(".L") || s.ends_with("-L"))
            {
                clean.pop();
                clean.push_str("left");
            } else if clean.ends_with('r')
                && (s.ends_with("_R") || s.ends_with("_r") || s.ends_with(".R") || s.ends_with("-R"))
            {
                clean.pop();
                clean.push_str("right");
            }
            clean
        };
        let target = norm(raw);
        ARKIT_52_NAMES.iter().position(|n| norm(n) == target)
    }

    pub fn get(&self, name: &str) -> f32 {
        Self::index_of(name).map(|i| self.weights[i]).unwrap_or(0.0)
    }

    pub fn set(&mut self, name: &str, value: f32) {
        if let Some(idx) = Self::index_of(name) {
            self.weights[idx] = clamp01(value);
        }
    }

    /// Map Kinect v1 FaceTrackLib Candide-3 6 Animation Units `[-1, +1]` into ARKit-52 `[0, 1]`.
    pub fn from_kinect_candide_au6(au: &[f32; 6]) -> Self {
        let mut bs = Self::default();
        let upper_lip = clamp01(au[0]);
        let jaw_open = clamp01(au[1]);
        let lip_stretch = au[2].clamp(-1.0, 1.0);
        let brow_lower = clamp01(au[3]);
        let lip_depress = clamp01(au[4]);
        let outer_brow = clamp01(au[5]);

        bs.set("mouthUpperUpLeft", upper_lip);
        bs.set("mouthUpperUpRight", upper_lip);
        bs.set("jawOpen", jaw_open);
        bs.set("mouthLowerDownLeft", jaw_open * 0.65);
        bs.set("mouthLowerDownRight", jaw_open * 0.65);

        if lip_stretch >= 0.0 {
            bs.set("mouthStretchLeft", lip_stretch);
            bs.set("mouthStretchRight", lip_stretch);
        } else {
            let smile = clamp01(-lip_stretch);
            bs.set("mouthSmileLeft", smile);
            bs.set("mouthSmileRight", smile);
        }

        bs.set("mouthFrownLeft", lip_depress);
        bs.set("mouthFrownRight", lip_depress);

        if brow_lower > 0.0 {
            bs.set("browDownLeft", brow_lower);
            bs.set("browDownRight", brow_lower);
        }
        if outer_brow > 0.0 {
            bs.set("browOuterUpLeft", outer_brow);
            bs.set("browOuterUpRight", outer_brow);
            bs.set("browInnerUp", outer_brow * 0.5);
        }
        bs
    }

    /// Blend active speech viseme (Oculus/Piper 15-viseme set) smoothly over tracked expression.
    pub fn overlay_viseme(&mut self, viseme: &str, weight: f32) {
        let w = clamp01(weight);
        match viseme {
            "AA" => {
                self.set("jawOpen", self.get("jawOpen").max(0.72 * w));
                self.set("mouthFunnel", 0.18 * w);
            }
            "E" | "I" => {
                self.set("jawOpen", self.get("jawOpen").max(0.32 * w));
                self.set("mouthSmileLeft", self.get("mouthSmileLeft").max(0.42 * w));
                self.set("mouthSmileRight", self.get("mouthSmileRight").max(0.42 * w));
            }
            "O" | "U" => {
                self.set("jawOpen", self.get("jawOpen").max(0.44 * w));
                self.set("mouthPucker", 0.78 * w);
                self.set("mouthFunnel", 0.55 * w);
            }
            "MBP" => {
                self.set("jawOpen", 0.02);
                self.set("mouthClose", 0.85 * w);
                self.set("mouthPressLeft", 0.65 * w);
                self.set("mouthPressRight", 0.65 * w);
            }
            "FV" => {
                self.set("jawOpen", self.get("jawOpen").max(0.16 * w));
                self.set("mouthRollLower", 0.70 * w);
            }
            "TH" | "DD" | "nn" | "L" | "RR" | "SS" | "CH" | "kk" => {
                self.set("jawOpen", self.get("jawOpen").max(0.26 * w));
                self.set("mouthFunnel", 0.25 * w);
            }
            _ => {}
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct GazeKinematicsStep {
    pub eye_yaw_deg: f32,
    pub eye_pitch_deg: f32,
    pub blink_weight: f32,
    pub vor_active: bool,
    pub saccade_active: bool,
    pub cognitive_state: CognitiveGazeState,
    pub gaze_vector: [f32; 3],
}

/// Biological oculomotor state machine (HCEP / SkyrimTrueGaze).
pub struct TrueGazeSolver {
    pub eye_yaw_deg: f32,
    pub eye_pitch_deg: f32,
    prev_head_yaw_deg: Option<f32>,
    prev_head_pitch_deg: Option<f32>,
    elapsed_s: f32,
    blink_timer_s: f32,
    blink_progress: f32,
    in_blink: bool,
    saccade_active: bool,
}

impl Default for TrueGazeSolver {
    fn default() -> Self {
        Self::new()
    }
}

impl TrueGazeSolver {
    pub const MAX_YAW_DEG: f32 = 32.0;
    pub const MAX_PITCH_DEG: f32 = 22.0;
    pub const VOR_GAIN: f32 = 0.85;
    pub const SACCADE_THRESHOLD_DEG: f32 = 3.0;
    pub const MAX_SACCADE_SPEED_DEG_S: f32 = 380.0;
    pub const BLINK_INTERVAL_S: f32 = 3.8;
    pub const BLINK_DURATION_S: f32 = 0.16;

    pub fn new() -> Self {
        Self {
            eye_yaw_deg: 0.0,
            eye_pitch_deg: 0.0,
            prev_head_yaw_deg: None,
            prev_head_pitch_deg: None,
            elapsed_s: 0.0,
            blink_timer_s: 0.0,
            blink_progress: 0.0,
            in_blink: false,
            saccade_active: false,
        }
    }

    pub fn step(
        &mut self,
        dt_s: f32,
        head_yaw_deg: f32,
        head_pitch_deg: f32,
        target_yaw_deg: f32,
        target_pitch_deg: f32,
        cognitive_state: CognitiveGazeState,
    ) -> GazeKinematicsStep {
        let step_dt = dt_s.clamp(0.001, 0.1);
        self.elapsed_s += step_dt;

        // 1. Vestibulo-Ocular Reflex (VOR) counter-rotation on head angular velocity
        let mut vor_active = false;
        if let (Some(py), Some(pp)) = (self.prev_head_yaw_deg, self.prev_head_pitch_deg) {
            let dy = head_yaw_deg - py;
            let dp = head_pitch_deg - pp;
            if dy.abs() > 0.05 || dp.abs() > 0.05 {
                vor_active = true;
                self.eye_yaw_deg -= Self::VOR_GAIN * dy;
                self.eye_pitch_deg -= Self::VOR_GAIN * dp;
            }
        }
        self.prev_head_yaw_deg = Some(head_yaw_deg);
        self.prev_head_pitch_deg = Some(head_pitch_deg);

        // 2. Law-8-neutral cognitive gaze modulation + physiological micro-drift
        let (cog_yaw, cog_pitch) = match cognitive_state {
            CognitiveGazeState::Thinking | CognitiveGazeState::Reflective => {
                let phase = (self.elapsed_s * 1.1).sin();
                (if phase >= 0.0 { 6.5 } else { -5.5 }, 4.5)
            }
            CognitiveGazeState::Listening | CognitiveGazeState::Distracted => {
                (2.0 * (self.elapsed_s * 0.7).sin(), 0.0)
            }
            CognitiveGazeState::Attentive | CognitiveGazeState::Speaking => (0.0, 0.0),
        };

        let drift_yaw = 0.4 * (self.elapsed_s * 2.3).sin() + 0.15 * (self.elapsed_s * 5.7).cos();
        let drift_pitch = 0.25 * (self.elapsed_s * 1.9).cos();

        let desired_yaw = (target_yaw_deg + cog_yaw + drift_yaw).clamp(-Self::MAX_YAW_DEG, Self::MAX_YAW_DEG);
        let desired_pitch =
            (target_pitch_deg + cog_pitch + drift_pitch).clamp(-Self::MAX_PITCH_DEG, Self::MAX_PITCH_DEG);

        // 3. Main-sequence ballistic saccade vs smooth pursuit
        let err_yaw = desired_yaw - self.eye_yaw_deg;
        let err_pitch = desired_pitch - self.eye_pitch_deg;
        let err_mag = err_yaw.hypot(err_pitch);

        if err_mag > Self::SACCADE_THRESHOLD_DEG {
            self.saccade_active = true;
            let speed = (45.0 + 18.0 * err_mag).min(Self::MAX_SACCADE_SPEED_DEG_S);
            let max_step = speed * step_dt;
            if err_mag <= max_step {
                self.eye_yaw_deg = desired_yaw;
                self.eye_pitch_deg = desired_pitch;
                self.saccade_active = false;
            } else {
                let scale = max_step / err_mag;
                self.eye_yaw_deg += err_yaw * scale;
                self.eye_pitch_deg += err_pitch * scale;
            }
        } else {
            self.saccade_active = false;
            let blend = (10.0 * step_dt).min(1.0);
            self.eye_yaw_deg += err_yaw * blend;
            self.eye_pitch_deg += err_pitch * blend;
        }

        self.eye_yaw_deg = self.eye_yaw_deg.clamp(-Self::MAX_YAW_DEG, Self::MAX_YAW_DEG);
        self.eye_pitch_deg = self.eye_pitch_deg.clamp(-Self::MAX_PITCH_DEG, Self::MAX_PITCH_DEG);

        // 4. Physiological blink envelope (suppressed mid-saccade)
        self.blink_timer_s += step_dt;
        let mut blink_weight = 0.0;
        if !self.in_blink && !self.saccade_active && self.blink_timer_s >= Self::BLINK_INTERVAL_S {
            self.in_blink = true;
            self.blink_timer_s = 0.0;
            self.blink_progress = 0.0;
        }
        if self.in_blink {
            self.blink_progress += step_dt / Self::BLINK_DURATION_S;
            if self.blink_progress >= 1.0 {
                self.in_blink = false;
                self.blink_progress = 0.0;
            } else {
                blink_weight = (PI * self.blink_progress).sin();
            }
        }

        let y_rad = self.eye_yaw_deg.to_radians();
        let p_rad = self.eye_pitch_deg.to_radians();
        let gaze_vector = [-y_rad.sin() * p_rad.cos(), p_rad.sin(), -y_rad.cos() * p_rad.cos()];

        GazeKinematicsStep {
            eye_yaw_deg: self.eye_yaw_deg,
            eye_pitch_deg: self.eye_pitch_deg,
            blink_weight,
            vor_active,
            saccade_active: self.saccade_active,
            cognitive_state,
            gaze_vector,
        }
    }
}

/// Validate that a candidate `Nexus-L` command verb is in `SAFE_LLM_NEXUS_COMMANDS`.
pub fn is_safe_nexus_command(verb: &str) -> bool {
    let normalized = verb.trim().to_ascii_uppercase();
    SAFE_LLM_NEXUS_COMMANDS.iter().any(|allowed| *allowed == normalized)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn law8_rejects_deceptive_state() {
        assert!(CognitiveGazeState::from_label_law8("ATTENTIVE").is_ok());
        assert!(CognitiveGazeState::from_label_law8("CognitiveState.DECEPTIVE").is_err());
    }

    #[test]
    fn candide_au_and_viseme_map_cleanly_into_arkit_52() {
        let au = [0.4, 0.8, -0.6, 0.2, 0.0, 0.5];
        let mut bs = ArkIt52Weights::from_kinect_candide_au6(&au);
        assert!((bs.get("jawOpen") - 0.8).abs() < 1e-5);
        assert!((bs.get("mouthSmileLeft") - 0.6).abs() < 1e-5);
        bs.overlay_viseme("O", 0.9);
        assert!(bs.get("mouthPucker") > 0.65);
    }

    #[test]
    fn true_gaze_vor_counter_rotates_on_head_turn() {
        let mut solver = TrueGazeSolver::new();
        let _ = solver.step(0.016, 0.0, 0.0, 0.0, 0.0, CognitiveGazeState::Attentive);
        let step2 = solver.step(0.016, 10.0, 0.0, 0.0, 0.0, CognitiveGazeState::Attentive);
        assert!(step2.vor_active);
        assert!(step2.eye_yaw_deg < -1.0);
    }

    #[test]
    fn nexus_allowlist_blocks_arbitrary_file_or_exec_verbs() {
        assert!(is_safe_nexus_command("MEMORY-SEARCH"));
        assert!(!is_safe_nexus_command("FILE-WRITE"));
        assert!(!is_safe_nexus_command("SHELL-EXEC"));
    }

    #[test]
    fn window_mode_one_key_toggle_round_trips() {
        let studio = WindowDisplayMode::DesktopStudio;
        let overlay = studio.toggle();
        assert_eq!(overlay, WindowDisplayMode::TransparentCompanionOverlay);
        assert_eq!(overlay.toggle(), WindowDisplayMode::DesktopStudio);
    }
}
