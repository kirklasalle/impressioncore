//! ImpressionCore Standalone Native Living Avatar & Official Virtual ID Engine (v1.3.0)
//! - Cinema PBR `wgpu` Dual-Avatar Renderer powered by OpenAvatarStudio's 163-Bone + 60-FACS
//!   CC0 MakeHuman Skeletal Human PBR+SSS (Mode A), Multi-Primitive Textured 52-ARKit `.glb`,
//!   and 60+ FPS Multi-Expression Photoreal Personas + Live Kinect/UVC Official Virtual ID (Mode B)
//! - Universal Sensor Bus: Xbox 360 Kinect v1 RGB-D + 4-Mic Hardware-AEC AND Any UVC RGB Camera
//! - Full-Duplex Voice Spine: Multi-Mic WASAPI Enumeration (auto-prefers Kinect 4-Mic Array,
//!   skips Stereo Mix), Live Visual VU Meter + VAD Threshold Marker, Stage Badges, Hands-Free VAD +
//!   Push-to-Talk (`Space`), Warm Offline `faster-whisper` (`tiny.en`), CUDA `Qwen3-1.7B` SSE,
//!   and Zero-Disk `piper.exe --output_raw` -> Win32 WASAPI Speaker Clock (`<2 ms` Barge-In)
//! - One-Key (`F11`) Toggle between Desktop Studio Window and Borderless DWM Transparent Companion

use std::env;
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use impression_avatar_core::{
    ArkIt52Weights, AvatarRenderMode, CognitiveGazeState, GazeKinematicsStep, TrueGazeSolver,
    WindowDisplayMode,
};
use impression_avatar_renderer::{
    discover_cc0_human_dir, discover_glb_files, save_rgba_png, CameraOrbit, Cc0EyeColor,
    Cc0HairStyle, Cc0SkinStyle, DualAvatarWgpuRenderer,
};
use impression_duplex_engine::{
    call_confined_mcp_tool, is_llama_server_healthy, DuplexOrchestrator, DuplexUiEvent,
    VoiceCaptureMode, VoicePipelineStage,
};
use impression_kinect_ffi::{CanonicalSensorFrame, KinectBridgeV3, Win32KillOnCloseJob};
use impression_media_onnx::{
    NativeBiometricEngine, SensorSelection, SharedVirtualIdVault, UnifiedSensorBus,
    VaultIdentitySummary,
};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{Key, NamedKey};
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::{Window, WindowId, WindowLevel};

#[repr(C)]
struct DwmMargins {
    cx_left_width: i32,
    cx_right_width: i32,
    cy_top_height: i32,
    cy_bottom_height: i32,
}

#[cfg(windows)]
#[link(name = "dwmapi")]
extern "system" {
    fn DwmExtendFrameIntoClientArea(hwnd: *mut c_void, p_mar_inset: *const DwmMargins) -> i32;
}

fn apply_win32_dwm_overlay_glass(window: &Window, transparent_overlay: bool) {
    #[cfg(windows)]
    if let Ok(handle) = window.window_handle() {
        if let RawWindowHandle::Win32(win32) = handle.as_raw() {
            let hwnd = win32.hwnd.get() as *mut c_void;
            let margins = if transparent_overlay {
                DwmMargins {
                    cx_left_width: -1,
                    cx_right_width: -1,
                    cy_top_height: -1,
                    cy_bottom_height: -1,
                }
            } else {
                DwmMargins {
                    cx_left_width: 0,
                    cx_right_width: 0,
                    cy_top_height: 0,
                    cy_bottom_height: 0,
                }
            };
            unsafe {
                let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);
            }
        }
    }
}

fn configure_sovereign_theme(ctx: &egui::Context) {
    // Strictly Cyan / Emerald / Amber / Obsidian-Slate HUD palette (Workspace Purple Ban honored)
    let mut visuals = egui::Visuals::dark();
    visuals.window_fill = egui::Color32::from_rgba_unmultiplied(10, 17, 28, 238);
    visuals.panel_fill = egui::Color32::from_rgba_unmultiplied(10, 17, 28, 238);
    visuals.widgets.noninteractive.bg_fill = egui::Color32::from_rgb(15, 25, 40);
    visuals.widgets.inactive.bg_fill = egui::Color32::from_rgb(18, 34, 52);
    visuals.widgets.hovered.bg_fill = egui::Color32::from_rgb(14, 78, 98);
    visuals.widgets.active.bg_fill = egui::Color32::from_rgb(8, 126, 152);
    visuals.selection.bg_fill = egui::Color32::from_rgb(6, 148, 162);
    visuals.hyperlink_color = egui::Color32::from_rgb(56, 189, 248);
    ctx.set_visuals(visuals);
}

fn resolve_repo_root() -> PathBuf {
    if let Ok(explicit) = env::var("IMPRESSIONCORE_PROJECT_ROOT") {
        let p = PathBuf::from(explicit);
        if p.is_dir() {
            return p;
        }
    }
    if let Ok(exe) = env::current_exe() {
        for ancestor in exe.ancestors() {
            if ancestor.join("bin").join("kinect_bridge_enhanced.dll").is_file()
                || ancestor.join("bin").join("ic_media_ort_bridge.dll").is_file()
            {
                return ancestor.to_path_buf();
            }
        }
    }
    env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

fn stage_badge_color(stage: VoicePipelineStage) -> egui::Color32 {
    match stage {
        VoicePipelineStage::MicOff => egui::Color32::from_rgb(100, 116, 139),
        VoicePipelineStage::WarmingStt | VoicePipelineStage::Transcribing => {
            egui::Color32::from_rgb(245, 158, 11)
        }
        VoicePipelineStage::ListeningReady => egui::Color32::from_rgb(34, 211, 238),
        VoicePipelineStage::HearingSpeech => egui::Color32::from_rgb(16, 235, 152),
        VoicePipelineStage::ThinkingLlm => egui::Color32::from_rgb(56, 189, 248),
        VoicePipelineStage::SpeakingTts => egui::Color32::from_rgb(52, 211, 153),
    }
}

fn draw_vu_meter_bar(ui: &mut egui::Ui, vu_rms: f32, threshold_rms: f32, width: f32) {
    let desired = egui::vec2(width, 13.0);
    let (rect, _) = ui.allocate_exact_size(desired, egui::Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, 3.0, egui::Color32::from_rgb(12, 20, 32));

    // Scale RMS [0.0 .. 0.14] cleanly across the meter width
    let scale = |r: f32| (r / 0.14).sqrt().clamp(0.0, 1.0);
    let fill_frac = scale(vu_rms);
    let thresh_frac = scale(threshold_rms);

    if fill_frac > 0.005 {
        let mut fill_rect = rect;
        fill_rect.set_width(rect.width() * fill_frac);
        let fill_col = if vu_rms >= threshold_rms {
            egui::Color32::from_rgb(16, 215, 138)
        } else {
            egui::Color32::from_rgb(14, 148, 172)
        };
        painter.rect_filled(fill_rect, 3.0, fill_col);
    }

    let tx = rect.left() + rect.width() * thresh_frac;
    painter.line_segment(
        [egui::pos2(tx, rect.top()), egui::pos2(tx, rect.bottom())],
        egui::Stroke::new(2.0_f32, egui::Color32::from_rgb(245, 158, 11)),
    );
    painter.rect_stroke(
        rect,
        3.0,
        egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(30, 52, 74)),
        egui::StrokeKind::Inside,
    );
}

// ============================================================================
// INTERACTIVE GPU WINDOW STATE (`wgpu` + `egui` + `winit` + `DuplexOrchestrator`)
// ============================================================================

struct GpuWindowContext {
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    adapter_label: String,
    egui_ctx: egui::Context,
    egui_state: egui_winit::State,
    egui_renderer: egui_wgpu::Renderer,
    avatar_renderer: DualAvatarWgpuRenderer,
}

const MAX_CHAT_LOG_ENTRIES: usize = 200;

struct LivingAvatarApp {
    repo_root: PathBuf,
    job_guard: Arc<Win32KillOnCloseJob>,
    sensor_bus: UnifiedSensorBus,
    biometrics: Option<NativeBiometricEngine>,
    duplex: DuplexOrchestrator,
    virtual_id_vault: Option<SharedVirtualIdVault>,
    vault_identities: Vec<VaultIdentitySummary>,
    selected_vault_did: Option<String>,
    last_bio_status: String,
    available_glbs: Vec<PathBuf>,
    gpu: Option<GpuWindowContext>,

    window_mode: WindowDisplayMode,
    avatar_mode: AvatarRenderMode,
    cognitive_state: CognitiveGazeState,
    true_gaze: TrueGazeSolver,
    last_frame_instant: Instant,
    fps_ema: f32,
    latest_sensor: CanonicalSensorFrame,
    manual_viseme: &'static str,
    manual_viseme_weight: f32,

    orbit_dragging: bool,
    last_cursor_pos: Option<(f64, f64)>,
    chat_input_focused: bool,

    chat_input: String,
    chat_log: Vec<(String, String)>,
    streaming_reply: String,
    llm_status_label: String,
    last_ttft_ms: Option<u64>,
    mic_pcm_scratch: Vec<i16>,

    status_banner: String,
    window_smoke_budget: Option<u32>,
    should_exit_smoke: bool,
}

impl LivingAvatarApp {
    fn new(
        repo_root: PathBuf,
        initial_window_mode: WindowDisplayMode,
        window_smoke: bool,
    ) -> Result<Self, String> {
        let job_guard = Arc::new(Win32KillOnCloseJob::new()?);
        let sensor_bus = UnifiedSensorBus::discover_passive(&repo_root);
        let media_bridge = sensor_bus.media_bridge();
        let biometrics = media_bridge
            .as_ref()
            .and_then(|mb| NativeBiometricEngine::initialize(Arc::clone(mb), &repo_root).ok());
        let duplex = DuplexOrchestrator::new(
            repo_root.clone(),
            Arc::clone(&job_guard),
            media_bridge,
        );
        let vault_path = SharedVirtualIdVault::default_db_path(&repo_root);
        let virtual_id_vault = SharedVirtualIdVault::open_or_create(&vault_path).ok();
        let vault_identities = virtual_id_vault
            .as_ref()
            .and_then(|v| v.list_identities().ok())
            .unwrap_or_default()
            .into_iter()
            .filter(|id| !id.revoked)
            .collect::<Vec<_>>();
        let selected_vault_did = vault_identities.last().map(|id| id.did.clone());
        let last_bio_status = if let Some(ref did) = selected_vault_did {
            format!(
                "Shared SQLite Vault ready ({} active DID(s); selected {}).",
                vault_identities.len(),
                &did[..did.len().min(26)]
            )
        } else {
            "Shared DPAPI + AES-256-GCM SQLite Vault ready (0 DIDs enrolled).".to_string()
        };
        if !window_smoke {
            // Pre-warm CPU faster-whisper tiny.en immediately in the background (0 MiB VRAM, no mic opened)
            duplex.warmup_whisper_async();
        }
        let available_glbs = discover_glb_files(&repo_root);

        let llm_up = is_llama_server_healthy();
        let llm_status_label = if llm_up {
            "ONLINE (127.0.0.1:8081)".to_string()
        } else {
            "STANDBY (auto-starts on Mic/Send)".to_string()
        };

        let status_banner = format!(
            "STANDBY READY — {} Kinect v1, {} Mic(s), Piper: {}",
            sensor_bus.kinect_count,
            sensor_bus.wasapi_mics.len(),
            duplex.piper_voice_label()
        );

        let dummy_frame = CanonicalSensorFrame {
            source: "simulated_standby",
            timestamp_us: 0,
            head_pitch_deg: 0.0,
            head_yaw_deg: 0.0,
            head_roll_deg: 0.0,
            head_translation_m: [0.0, 0.0, 1.15],
            blendshapes: ArkIt52Weights::default(),
            face_tracked: false,
            skeleton_tracked: false,
            depth_liveness_rms_mm: 0.0,
            audio_doa_deg: None,
            audio_confidence: 0.0,
            audio_aec_mode: 0,
        };

        Ok(Self {
            repo_root,
            job_guard,
            sensor_bus,
            biometrics,
            duplex,
            virtual_id_vault,
            vault_identities,
            selected_vault_did,
            last_bio_status,
            available_glbs,
            gpu: None,
            window_mode: initial_window_mode,
            avatar_mode: AvatarRenderMode::Twin3DVrm,
            cognitive_state: CognitiveGazeState::Attentive,
            true_gaze: TrueGazeSolver::new(),
            last_frame_instant: Instant::now(),
            fps_ema: 60.0,
            latest_sensor: dummy_frame,
            manual_viseme: "sil",
            manual_viseme_weight: 0.85,
            orbit_dragging: false,
            last_cursor_pos: None,
            chat_input_focused: false,
            chat_input: String::new(),
            chat_log: Vec::new(),
            streaming_reply: String::new(),
            llm_status_label,
            last_ttft_ms: None,
            mic_pcm_scratch: vec![0i16; 3200],
            status_banner,
            window_smoke_budget: if window_smoke { Some(0) } else { None },
            should_exit_smoke: false,
        })
    }

    fn push_chat_log(&mut self, role: &str, msg: String) {
        self.chat_log.push((role.to_string(), msg));
        if self.chat_log.len() > MAX_CHAT_LOG_ENTRIES {
            let excess = self.chat_log.len() - MAX_CHAT_LOG_ENTRIES;
            self.chat_log.drain(..excess);
        }
    }

    fn toggle_window_mode(&mut self) {
        self.window_mode = self.window_mode.toggle();
        if let Some(gpu) = &self.gpu {
            let is_overlay = matches!(
                self.window_mode,
                WindowDisplayMode::TransparentCompanionOverlay
            );
            gpu.window.set_decorations(!is_overlay);
            gpu.window.set_window_level(if is_overlay {
                WindowLevel::AlwaysOnTop
            } else {
                WindowLevel::Normal
            });
            apply_win32_dwm_overlay_glass(&gpu.window, is_overlay);
        }
    }

    fn capture_uv_likeness(&mut self) {
        let Some(gpu) = &mut self.gpu else {
            return;
        };
        if let Some((w, h, ref bgra)) = self.sensor_bus.latest_rgb_frame {
            match gpu.avatar_renderer.upload_likeness_bgra(
                &gpu.queue,
                bgra,
                w,
                h,
                self.sensor_bus.latest_face_bbox,
            ) {
                Ok(()) => {
                    self.avatar_mode = AvatarRenderMode::PhotorealUvLikeness;
                    self.status_banner = format!(
                        "Captured live {w}x{h} Official Virtual ID into 60 FPS Photoreal Animator."
                    );
                }
                Err(e) => self.status_banner = format!("Virtual ID capture failed: {e}"),
            }
        } else {
            self.avatar_mode = AvatarRenderMode::PhotorealUvLikeness;
            self.status_banner =
                "Switched to Mode B Photoreal Persona (start Kinect/UVC camera first to capture your own portrait)."
                    .to_string();
        }
    }

    fn capture_face_embedding_512d(&self) -> Result<([f32; 512], &'static str), String> {
        let bio = self
            .biometrics
            .as_ref()
            .ok_or_else(|| "ONNX Biometric engine unavailable.".to_string())?;
        let (w, h, bgra, bbox, liveness_src) =
            if let Some((rw, rh, ref buf)) = self.sensor_bus.latest_rgb_frame {
                let src = match self.sensor_bus.active_selection() {
                    SensorSelection::KinectV1(_) => "kinect_3d_depth_veto",
                    SensorSelection::UvcRgbCamera { .. } => "uvc_texture_liveness",
                    SensorSelection::StandbySimulated => "standby_demo",
                };
                (rw, rh, buf.clone(), self.sensor_bus.latest_face_bbox, src)
            } else {
                let sw = 160u32;
                let sh = 160u32;
                let mut buf = vec![40u8; (sw * sh * 4) as usize];
                for y in 24..136 {
                    for x in 32..128 {
                        let i = ((y * sw + x) * 4) as usize;
                        buf[i] = 115;
                        buf[i + 1] = 148;
                        buf[i + 2] = 198;
                        buf[i + 3] = 255;
                    }
                }
                (sw, sh, buf, Some([32, 24, 96, 112]), "standby_demo")
            };
        let emb = bio.encode_face_bgra_512d_aligned(&bgra, w, h, bbox, None)?;
        Ok((emb, liveness_src))
    }

    fn run_native_vault_enroll(&mut self) {
        let (vec512, liveness_method) = match self.capture_face_embedding_512d() {
            Ok(v) => v,
            Err(e) => {
                self.last_bio_status = format!("ArcFace ONNX error: {e}");
                return;
            }
        };
        let Some(ref vault) = self.virtual_id_vault else {
            self.last_bio_status = "Shared Virtual ID SQLite Vault unavailable.".to_string();
            return;
        };
        match vault.enroll_identity("Native Studio Operator", &vec512, None, liveness_method) {
            Ok((did, _manifest)) => {
                self.vault_identities = vault
                    .list_identities()
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|id| !id.revoked)
                    .collect();
                self.selected_vault_did = Some(did.clone());
                self.last_bio_status = format!(
                    "Enrolled & AES-256-GCM+DPAPI sealed in shared SQLite vault: {}",
                    &did[..did.len().min(30)]
                );
            }
            Err(e) => self.last_bio_status = format!("Vault enrollment failed: {e}"),
        }
    }

    fn run_native_vault_verify(&mut self) {
        let Some(did) = self.selected_vault_did.clone() else {
            self.run_native_vault_enroll();
            return;
        };
        let (vec512, _src) = match self.capture_face_embedding_512d() {
            Ok(v) => v,
            Err(e) => {
                self.last_bio_status = format!("ArcFace ONNX error: {e}");
                return;
            }
        };
        let Some(ref vault) = self.virtual_id_vault else {
            self.last_bio_status = "Shared Virtual ID SQLite Vault unavailable.".to_string();
            return;
        };
        match vault.verify_identity(&did, Some(&vec512), None, 0.72, 0.70, false) {
            Ok(res) => {
                let sim_s = res
                    .face_similarity
                    .map(|s| format!("{s:.4}"))
                    .unwrap_or_else(|| "n/a".to_string());
                self.last_bio_status = format!(
                    "Shared Vault Verified={} ({}) | cos={} | tier={}",
                    res.verified, res.reason, sim_s, res.assurance_tier
                );
            }
            Err(e) => self.last_bio_status = format!("Vault verify error: {e}"),
        }
    }

    fn draw_ui_and_collect_actions(&mut self, ctx: &egui::Context) {
        let mut want_toggle_overlay = false;
        let mut want_toggle_duplex_mic = false;
        let mut want_change_mic: Option<i32> = None;
        let mut want_barge_in = false;
        let mut want_test_voice = false;
        let mut ptt_button_down = false;

        let stage = self.duplex.pipeline_stage();
        let hw_aec = matches!(
            self.sensor_bus.active_selection(),
            SensorSelection::KinectV1(_)
        );
        let vad_thresh = self.duplex.current_vad_threshold(hw_aec);

        if matches!(
            self.window_mode,
            WindowDisplayMode::TransparentCompanionOverlay
        ) {
            egui::Area::new(egui::Id::new("overlay_hud_pill"))
                .anchor(egui::Align2::RIGHT_TOP, egui::vec2(-12.0, 12.0))
                .show(ctx, |ui| {
                    egui::Frame::NONE
                        .fill(egui::Color32::from_rgba_unmultiplied(8, 18, 28, 218))
                        .corner_radius(6.0)
                        .inner_margin(egui::Margin::symmetric(8, 5))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.colored_label(
                                    egui::Color32::from_rgb(16, 185, 129),
                                    format!("{:.0} FPS", self.fps_ema),
                                );
                                ui.colored_label(stage_badge_color(stage), stage.badge_label());
                                draw_vu_meter_bar(
                                    ui,
                                    self.duplex.smoothed_vu_rms,
                                    vad_thresh,
                                    58.0,
                                );
                                let mic_lbl = if self.duplex.duplex_mic_enabled {
                                    "Mic: ON"
                                } else {
                                    "Mic: OFF"
                                };
                                if ui.small_button(mic_lbl).clicked() {
                                    want_toggle_duplex_mic = true;
                                }
                                if self.duplex.speaker_playing && ui.small_button("Stop").clicked()
                                {
                                    want_barge_in = true;
                                }
                                if ui.small_button("Studio [F11]").clicked() {
                                    want_toggle_overlay = true;
                                }
                            });
                        });
                });

            if want_toggle_duplex_mic {
                let next = !self.duplex.duplex_mic_enabled;
                let idx = self.duplex.selected_mic_index;
                let _ = self
                    .duplex
                    .set_duplex_mic_enabled(next, idx, &self.job_guard);
            }
            if want_barge_in {
                self.duplex.trigger_barge_in("overlay_stop_button");
                self.cognitive_state = CognitiveGazeState::Attentive;
            }
            if want_toggle_overlay {
                self.toggle_window_mode();
            }
            return;
        }

        let mut want_activate: Option<SensorSelection> = None;
        let mut want_capture_uv = false;
        let mut want_select_persona: Option<usize> = None;
        let mut want_bio_enroll = false;
        let mut want_bio_verify = false;
        let mut want_load_glb: Option<PathBuf> = None;
        let mut want_clear_glb = false;
        let mut want_rescan_glbs = false;
        let mut want_reset_camera = false;
        let mut want_warm_llm = false;
        let mut want_send_chat = false;

        let mut next_skin = self.gpu.as_ref().map(|g| g.avatar_renderer.cc0_config.skin_style);
        let mut next_hair = self.gpu.as_ref().map(|g| g.avatar_renderer.cc0_config.hair_style);
        let mut next_eye = self.gpu.as_ref().map(|g| g.avatar_renderer.cc0_config.eye_color);
        let mut next_full_body = self.gpu.as_ref().map(|g| g.avatar_renderer.cc0_config.full_body);

        egui::SidePanel::left("studio_control_dock")
            .exact_width(384.0)
            .resizable(false)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    ui.add_space(4.0);
                    ui.heading(
                        egui::RichText::new("IMPRESSIONCORE NATIVE AVATAR")
                            .color(egui::Color32::from_rgb(34, 211, 238))
                            .strong(),
                    );
                    ui.label(
                        egui::RichText::new(
                            "163-Bone CC0 PBR+SSS · Photoreal Personas · Zero-Disk Duplex",
                        )
                        .size(11.0)
                        .color(egui::Color32::from_rgb(148, 163, 184)),
                    );
                    ui.separator();

                    if let Some(gpu) = &self.gpu {
                        ui.label(
                            egui::RichText::new(format!("GPU: {}", gpu.adapter_label))
                                .monospace()
                                .size(10.5)
                                .color(egui::Color32::from_rgb(56, 189, 248)),
                        );
                    }
                    ui.horizontal(|ui| {
                        ui.colored_label(
                            egui::Color32::from_rgb(16, 185, 129),
                            format!("FPS: {:.1}", self.fps_ema),
                        );
                        ui.separator();
                        ui.label(format!("Sensor: {}", self.latest_sensor.source));
                        if ui.small_button("Reset View").clicked() {
                            want_reset_camera = true;
                        }
                    });
                    if ui
                        .button("Switch to Transparent Desktop Companion [F11]")
                        .clicked()
                    {
                        want_toggle_overlay = true;
                    }

                    ui.separator();
                    ui.label(
                        egui::RichText::new("1. UNIVERSAL SENSOR BUS (EXPLICIT CONSENT)")
                            .strong()
                            .color(egui::Color32::from_rgb(34, 211, 238)),
                    );
                    ui.horizontal_wrapped(|ui| {
                        let is_standby = matches!(
                            self.sensor_bus.active_selection(),
                            SensorSelection::StandbySimulated
                        );
                        if ui.selectable_label(is_standby, "Standby (OFF)").clicked() {
                            want_activate = Some(SensorSelection::StandbySimulated);
                        }
                        if self.sensor_bus.kinect_count > 0 {
                            let is_kinect = matches!(
                                self.sensor_bus.active_selection(),
                                SensorSelection::KinectV1(_)
                            );
                            if ui
                                .selectable_label(is_kinect, "Xbox 360 Kinect v1")
                                .clicked()
                            {
                                want_activate = Some(SensorSelection::KinectV1(0));
                            }
                        }
                        for (idx, name) in &self.sensor_bus.uvc_cameras {
                            let active_uvc = matches!(
                                self.sensor_bus.active_selection(),
                                SensorSelection::UvcRgbCamera { index, .. } if index == idx
                            );
                            if ui
                                .selectable_label(active_uvc, format!("UVC #{idx}: {name}"))
                                .clicked()
                            {
                                want_activate = Some(SensorSelection::UvcRgbCamera {
                                    index: *idx,
                                    name: name.clone(),
                                });
                            }
                        }
                    });
                    ui.label(
                        egui::RichText::new(format!(
                            "Pose Y:{:+.1}° P:{:+.1}° R:{:+.1}° | Depth:{:.1}mm | DOA:{}",
                            self.latest_sensor.head_yaw_deg,
                            self.latest_sensor.head_pitch_deg,
                            self.latest_sensor.head_roll_deg,
                            self.latest_sensor.depth_liveness_rms_mm,
                            self.latest_sensor
                                .audio_doa_deg
                                .map(|d| format!(
                                    "{d:+.1}° (AEC={})",
                                    self.latest_sensor.audio_aec_mode
                                ))
                                .unwrap_or_else(|| "n/a".to_string())
                        ))
                        .monospace()
                        .size(10.0),
                    );

                    ui.separator();
                    ui.label(
                        egui::RichText::new("2. AVATAR ENGINE (CC0 163-BONE PBR & PHOTOREAL)")
                            .strong()
                            .color(egui::Color32::from_rgb(16, 185, 129)),
                    );
                    ui.horizontal(|ui| {
                        ui.selectable_value(
                            &mut self.avatar_mode,
                            AvatarRenderMode::Twin3DVrm,
                            "Mode A: CC0 3D Human PBR",
                        );
                        ui.selectable_value(
                            &mut self.avatar_mode,
                            AvatarRenderMode::PhotorealUvLikeness,
                            "Mode B: Photoreal / Virtual ID",
                        );
                    });

                    if self.avatar_mode == AvatarRenderMode::Twin3DVrm {
                        if let (
                            Some(ref mut skin),
                            Some(ref mut hair),
                            Some(ref mut eye),
                            Some(ref mut fb),
                        ) = (
                            &mut next_skin,
                            &mut next_hair,
                            &mut next_eye,
                            &mut next_full_body,
                        ) {
                            ui.horizontal_wrapped(|ui| {
                                ui.label("Skin:");
                                ui.selectable_value(skin, Cc0SkinStyle::Male, "Male");
                                ui.selectable_value(skin, Cc0SkinStyle::Female, "Female");
                                ui.separator();
                                ui.label("Eyes:");
                                ui.selectable_value(eye, Cc0EyeColor::Blue, "Blue");
                                ui.selectable_value(eye, Cc0EyeColor::Green, "Green");
                                ui.selectable_value(eye, Cc0EyeColor::Brown, "Brown");
                                ui.separator();
                                ui.checkbox(fb, "Full Body");
                            });
                            ui.horizontal_wrapped(|ui| {
                                ui.label("Hair:");
                                ui.selectable_value(hair, Cc0HairStyle::ShortCrop, "Short");
                                ui.selectable_value(hair, Cc0HairStyle::SidePart, "Side Part");
                                ui.selectable_value(hair, Cc0HairStyle::LongBob, "Bob");
                                ui.selectable_value(hair, Cc0HairStyle::Afro, "Afro");
                                ui.selectable_value(hair, Cc0HairStyle::None, "None");
                            });
                        }

                        ui.horizontal_wrapped(|ui| {
                            if let Some(gpu) = &self.gpu {
                                if let Some(glb_name) = gpu.avatar_renderer.active_glb_name() {
                                    if ui
                                        .button(format!("Back to CC0 Human (Unload {glb_name})"))
                                        .clicked()
                                    {
                                        want_clear_glb = true;
                                    }
                                }
                            }
                            if ui.small_button("Rescan .glb/.vrm").clicked() {
                                want_rescan_glbs = true;
                            }
                        });
                        if !self.available_glbs.is_empty() {
                            ui.horizontal_wrapped(|ui| {
                                for p in &self.available_glbs {
                                    let fname = p
                                        .file_name()
                                        .map(|s| s.to_string_lossy().into_owned())
                                        .unwrap_or_default();
                                    if ui.small_button(format!("GLB: {fname}")).clicked() {
                                        want_load_glb = Some(p.clone());
                                    }
                                }
                            });
                        }
                    } else if let Some(gpu) = &self.gpu {
                        ui.label(
                            egui::RichText::new(format!(
                                "Active Persona: {}",
                                gpu.avatar_renderer.active_persona_rig.label
                            ))
                            .size(10.5)
                            .color(egui::Color32::from_rgb(56, 189, 248)),
                        );
                        ui.horizontal_wrapped(|ui| {
                            for (idx, entry) in gpu.avatar_renderer.personas.iter().enumerate() {
                                let is_sel = gpu.avatar_renderer.active_persona_idx == Some(idx);
                                if ui.selectable_label(is_sel, &entry.label).clicked() {
                                    want_select_persona = Some(idx);
                                }
                            }
                        });
                        if ui
                            .button("Capture Live Kinect / Camera Virtual ID Portrait")
                            .clicked()
                        {
                            want_capture_uv = true;
                        }
                    }

                    ui.separator();
                    ui.label(
                        egui::RichText::new("3. FULL-DUPLEX VOICE & QWEN3-1.7B BRAIN")
                            .strong()
                            .color(egui::Color32::from_rgb(16, 185, 129)),
                    );

                    // Live Stage Banner + VU Meter
                    egui::Frame::NONE
                        .fill(egui::Color32::from_rgb(12, 22, 36))
                        .corner_radius(4.0)
                        .inner_margin(egui::Margin::symmetric(7, 5))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(
                                    egui::RichText::new(format!("● {}", stage.badge_label()))
                                        .strong()
                                        .size(11.5)
                                        .color(stage_badge_color(stage)),
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui.small_button("Test Voice").clicked() {
                                            want_test_voice = true;
                                        }
                                    },
                                );
                            });
                            ui.horizontal(|ui| {
                                ui.label(egui::RichText::new("Mic VU:").size(10.0).monospace());
                                draw_vu_meter_bar(
                                    ui,
                                    self.duplex.smoothed_vu_rms,
                                    vad_thresh,
                                    225.0,
                                );
                                ui.label(
                                    egui::RichText::new(format!("{:.3}", self.duplex.live_mic_rms))
                                        .size(10.0)
                                        .monospace(),
                                );
                            });
                        });

                    // Microphone Device Dropdown
                    let cur_mic_idx = self.duplex.selected_mic_index;
                    let selected_mic_text = if cur_mic_idx < 0 {
                        "Auto (Prefer Kinect 4-Mic Array)".to_string()
                    } else {
                        self.sensor_bus
                            .wasapi_mics
                            .iter()
                            .find(|(i, _)| *i == cur_mic_idx)
                            .map(|(i, n)| format!("#{i}: {n}"))
                            .unwrap_or_else(|| "Auto (Prefer Kinect 4-Mic Array)".to_string())
                    };
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new("Mic:").size(10.5));
                        egui::ComboBox::from_id_salt("wasapi_mic_selector")
                            .width(305.0)
                            .selected_text(selected_mic_text)
                            .show_ui(ui, |ui| {
                                if ui
                                    .selectable_label(
                                        cur_mic_idx < 0,
                                        "Auto (Prefer Kinect 4-Mic Array, skip Stereo Mix)",
                                    )
                                    .clicked()
                                {
                                    want_change_mic = Some(-1);
                                }
                                for (idx, name) in &self.sensor_bus.wasapi_mics {
                                    if ui
                                        .selectable_label(
                                            cur_mic_idx == *idx,
                                            format!("#{idx}: {name}"),
                                        )
                                        .clicked()
                                    {
                                        want_change_mic = Some(*idx);
                                    }
                                }
                            });
                    });
                    if !self.duplex.active_mic_name.is_empty() {
                        ui.label(
                            egui::RichText::new(format!(
                                "Active Input: {}",
                                self.duplex.active_mic_name
                            ))
                            .monospace()
                            .size(10.0)
                            .color(egui::Color32::from_rgb(52, 211, 153)),
                        );
                    }

                    // Hands-Free VAD vs Push-to-Talk Toggle
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new("Mode:").size(10.5));
                        ui.selectable_value(
                            &mut self.duplex.capture_mode,
                            VoiceCaptureMode::HandsFreeVad,
                            "Hands-Free VAD",
                        );
                        ui.selectable_value(
                            &mut self.duplex.capture_mode,
                            VoiceCaptureMode::PushToTalk,
                            "Push-to-Talk (Hold Space)",
                        );
                    });

                    ui.horizontal(|ui| {
                        let mic_btn = if self.duplex.duplex_mic_enabled {
                            "Stop Full-Duplex Mic"
                        } else {
                            "Start Full-Duplex Mic"
                        };
                        if ui.button(mic_btn).clicked() {
                            want_toggle_duplex_mic = true;
                        }
                        if self.duplex.capture_mode == VoiceCaptureMode::PushToTalk
                            && self.duplex.duplex_mic_enabled
                        {
                            let ptt_resp = ui.add(
                                egui::Button::new("Hold to Talk")
                                    .sense(egui::Sense::click_and_drag()),
                            );
                            if ptt_resp.is_pointer_button_down_on() {
                                ptt_button_down = true;
                            }
                        }
                        if ui.button("Barge-In [Flush]").clicked() {
                            want_barge_in = true;
                        }
                    });

                    ui.label(
                        egui::RichText::new(format!("STT: {}", self.duplex.stt_status_label))
                            .monospace()
                            .size(10.0)
                            .color(if self.duplex.stt_ready {
                                egui::Color32::from_rgb(52, 211, 153)
                            } else {
                                egui::Color32::from_rgb(245, 158, 11)
                            }),
                    );
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            egui::RichText::new(format!("LLM: {}", self.llm_status_label))
                                .monospace()
                                .size(10.0)
                                .color(egui::Color32::from_rgb(56, 189, 248)),
                        );
                        if ui.small_button("Warm LLM").clicked() {
                            want_warm_llm = true;
                        }
                        if let Some(ms) = self.last_ttft_ms {
                            ui.label(
                                egui::RichText::new(format!("TTFT:{ms}ms"))
                                    .monospace()
                                    .size(10.0),
                            );
                        }
                    });

                    ui.horizontal(|ui| {
                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut self.chat_input)
                                .desired_width(290.0)
                                .hint_text("Speak or type to ImpressionCore..."),
                        );
                        self.chat_input_focused = resp.has_focus();
                        if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            want_send_chat = true;
                        }
                        if ui.button("Send").clicked() {
                            want_send_chat = true;
                        }
                    });

                    egui::Frame::NONE
                        .fill(egui::Color32::from_rgb(8, 14, 24))
                        .corner_radius(4.0)
                        .inner_margin(egui::Margin::symmetric(6, 5))
                        .show(ui, |ui| {
                            egui::ScrollArea::vertical()
                                .id_salt("duplex_chat_scroll")
                                .max_height(125.0)
                                .stick_to_bottom(true)
                                .show(ui, |ui| {
                                    if self.chat_log.is_empty() && self.streaming_reply.is_empty() {
                                        ui.label(
                                            egui::RichText::new(
                                                "Click Start Full-Duplex Mic and speak (watch the green Mic VU bar cross the amber line), or type a message.",
                                            )
                                            .size(10.5)
                                            .color(egui::Color32::from_rgb(100, 116, 139)),
                                        );
                                    }
                                    for (role, msg) in &self.chat_log {
                                        let col = if role.starts_with("YOU") {
                                            egui::Color32::from_rgb(56, 189, 248)
                                        } else if role.starts_with("NEXUS") {
                                            egui::Color32::from_rgb(245, 158, 11)
                                        } else {
                                            egui::Color32::from_rgb(167, 243, 208)
                                        };
                                        ui.label(
                                            egui::RichText::new(format!("{role}: {msg}"))
                                                .size(11.0)
                                                .color(col),
                                        );
                                    }
                                    if !self.streaming_reply.is_empty() {
                                        ui.label(
                                            egui::RichText::new(format!(
                                                "AVATAR: {} ▍",
                                                self.streaming_reply
                                            ))
                                            .size(11.0)
                                            .color(egui::Color32::from_rgb(52, 211, 153)),
                                        );
                                    }
                                });
                        });

                    ui.separator();
                    ui.label(
                        egui::RichText::new("4. TRUEGAZE (HCEP) & MANUAL VISEME TEST")
                            .strong()
                            .color(egui::Color32::from_rgb(245, 158, 11)),
                    );
                    ui.horizontal_wrapped(|ui| {
                        for (state, label) in [
                            (CognitiveGazeState::Attentive, "ATTENTIVE"),
                            (CognitiveGazeState::Listening, "LISTENING"),
                            (CognitiveGazeState::Thinking, "THINKING"),
                            (CognitiveGazeState::Speaking, "SPEAKING"),
                        ] {
                            ui.selectable_value(&mut self.cognitive_state, state, label);
                        }
                    });
                    ui.horizontal_wrapped(|ui| {
                        ui.label("Viseme:");
                        for vis in ["sil", "AA", "E", "O", "MBP", "FV"] {
                            ui.selectable_value(&mut self.manual_viseme, vis, vis);
                        }
                    });

                    ui.separator();
                    ui.label(
                        egui::RichText::new("5. OFFICIAL VIRTUAL ID (SHARED DPAPI + AES-256-GCM)")
                            .strong()
                            .color(egui::Color32::from_rgb(34, 211, 238)),
                    );
                    ui.horizontal_wrapped(|ui| {
                        if ui.button("Enroll W3C DID").clicked() {
                            want_bio_enroll = true;
                        }
                        if ui
                            .add_enabled(
                                self.selected_vault_did.is_some(),
                                egui::Button::new("Verify vs Vault DID"),
                            )
                            .clicked()
                        {
                            want_bio_verify = true;
                        }
                    });
                    ui.label(
                        egui::RichText::new(&self.last_bio_status)
                            .monospace()
                            .size(10.0)
                            .color(egui::Color32::from_rgb(167, 243, 208)),
                    );

                    ui.separator();
                    ui.label(
                        egui::RichText::new(&self.status_banner)
                            .size(10.0)
                            .color(egui::Color32::from_rgb(148, 163, 184)),
                    );
                });
            });

        if let Some(gpu) = &mut self.gpu {
            if let Some(s) = next_skin {
                gpu.avatar_renderer.cc0_config.skin_style = s;
            }
            if let Some(h) = next_hair {
                gpu.avatar_renderer.cc0_config.hair_style = h;
            }
            if let Some(e) = next_eye {
                gpu.avatar_renderer.cc0_config.eye_color = e;
            }
            if let Some(fb) = next_full_body {
                gpu.avatar_renderer.cc0_config.full_body = fb;
            }
            if want_reset_camera {
                gpu.avatar_renderer.camera_orbit = CameraOrbit::default();
            }
        }

        if self.duplex.capture_mode == VoiceCaptureMode::PushToTalk && !self.chat_input_focused {
            let space_down = ctx.input(|i| i.key_down(egui::Key::Space));
            self.duplex.set_ptt_held(space_down || ptt_button_down);
        }

        if want_toggle_overlay {
            self.toggle_window_mode();
        }
        if want_warm_llm {
            self.duplex.ensure_llama_server_async(&self.job_guard);
            self.llm_status_label = "Starting llama-server on 127.0.0.1:8081...".to_string();
        }
        if want_test_voice {
            self.duplex.speak_direct_test_phrase(
                "ImpressionCore full duplex voice and lip sync are online.",
            );
            self.status_banner = "Playing Piper -> WASAPI test phrase.".to_string();
        }
        if let Some(new_mic_idx) = want_change_mic {
            self.duplex.selected_mic_index = new_mic_idx;
            if self.duplex.duplex_mic_enabled {
                match self
                    .duplex
                    .set_duplex_mic_enabled(true, new_mic_idx, &self.job_guard)
                {
                    Ok(()) => {
                        self.status_banner =
                            format!("Switched active mic to '{}'", self.duplex.active_mic_name);
                    }
                    Err(e) => self.status_banner = format!("Mic switch error: {e}"),
                }
            }
        }
        if want_toggle_duplex_mic {
            let next = !self.duplex.duplex_mic_enabled;
            let idx = self.duplex.selected_mic_index;
            match self
                .duplex
                .set_duplex_mic_enabled(next, idx, &self.job_guard)
            {
                Ok(()) => {
                    self.cognitive_state = if next {
                        CognitiveGazeState::Listening
                    } else {
                        CognitiveGazeState::Attentive
                    };
                    self.status_banner = if next {
                        format!("Full-Duplex Mic LIVE on '{}'", self.duplex.active_mic_name)
                    } else {
                        "Full-Duplex Mic STOPPED".to_string()
                    };
                }
                Err(e) => self.status_banner = format!("Mic error: {e}"),
            }
        }
        if want_barge_in {
            self.duplex.trigger_barge_in("operator_barge_in");
            self.streaming_reply.clear();
            self.cognitive_state = if self.duplex.duplex_mic_enabled {
                CognitiveGazeState::Listening
            } else {
                CognitiveGazeState::Attentive
            };
        }
        if want_send_chat {
            let prompt = self.chat_input.trim().to_string();
            if !prompt.is_empty() {
                self.chat_input.clear();
                self.push_chat_log("YOU", prompt.clone());
                self.streaming_reply.clear();
                self.cognitive_state = CognitiveGazeState::Thinking;
                self.duplex.submit_user_turn(&prompt, &self.job_guard);
            }
        }
        if let Some(sel) = want_activate {
            match self.sensor_bus.activate(sel.clone()) {
                Ok(()) => self.status_banner = format!("Active sensor switched to {sel:?}"),
                Err(e) => self.status_banner = format!("Sensor activation error: {e}"),
            }
        }
        if let Some(p_idx) = want_select_persona {
            if let Some(gpu) = &mut self.gpu {
                match gpu.avatar_renderer.select_studio_persona(p_idx) {
                    Ok(lbl) => self.status_banner = format!("Loaded Photoreal Persona: {lbl}"),
                    Err(e) => self.status_banner = format!("Persona load error: {e}"),
                }
            }
        }
        if want_capture_uv {
            self.capture_uv_likeness();
        }
        if want_bio_enroll {
            self.run_native_vault_enroll();
        }
        if want_bio_verify {
            self.run_native_vault_verify();
        }
        if want_rescan_glbs {
            self.available_glbs = discover_glb_files(&self.repo_root);
            self.status_banner = format!(
                "Scanned avatar folders: {} .glb/.vrm file(s) found.",
                self.available_glbs.len()
            );
        }
        if want_clear_glb {
            if let Some(gpu) = &mut self.gpu {
                gpu.avatar_renderer.clear_custom_glb();
                self.status_banner = "Active rig: 163-Bone CC0 MakeHuman PBR+SSS.".to_string();
            }
        }
        if let Some(path) = want_load_glb {
            if let Some(gpu) = &mut self.gpu {
                match gpu.avatar_renderer.load_custom_glb(&gpu.device, &path) {
                    Ok(summary) => {
                        self.avatar_mode = AvatarRenderMode::Twin3DVrm;
                        self.status_banner = format!("Loaded 3D GLB: {summary}");
                    }
                    Err(e) => self.status_banner = format!("GLB/VRM load error: {e}"),
                }
            }
        }
    }

    fn render_frame(&mut self) {
        let now = Instant::now();
        let dt = now
            .duration_since(self.last_frame_instant)
            .as_secs_f32()
            .clamp(0.001, 0.1);
        self.last_frame_instant = now;
        let inst_fps = 1.0 / dt;
        self.fps_ema = self.fps_ema * 0.92 + inst_fps * 0.08;

        let mut sensor_frame = self.sensor_bus.poll_frame();

        if self.duplex.duplex_mic_enabled {
            let (n, mic_rms, hw_aec) = self
                .sensor_bus
                .read_duplex_mic_pcm16(&mut self.mic_pcm_scratch);
            if n > 0 {
                self.duplex
                    .ingest_mic_pcm16(&self.mic_pcm_scratch[..n], mic_rms, hw_aec);
            }
        }

        let (events, auto_viseme, auto_weight, auto_speaking) = self.duplex.poll_frame_step(dt);
        for ev in events {
            match ev {
                DuplexUiEvent::LlmStatus(s) => self.llm_status_label = s,
                DuplexUiEvent::SttStatus { label, .. } => {
                    self.status_banner = format!("STT: {label}");
                }
                DuplexUiEvent::SttEmptyUtterance => {
                    self.status_banner =
                        "Heard brief sound, but no clear words detected — try speaking slightly closer."
                            .to_string();
                }
                DuplexUiEvent::UserTranscript(txt) => {
                    self.status_banner = format!("Heard: \"{txt}\" -> querying Qwen3-1.7B...");
                    self.push_chat_log("YOU (VOICE)", txt.clone());
                    self.streaming_reply.clear();
                    self.cognitive_state = CognitiveGazeState::Thinking;
                    self.duplex.submit_user_turn(&txt, &self.job_guard);
                }
                DuplexUiEvent::AssistantTurnStart { .. } => {
                    self.streaming_reply.clear();
                    self.cognitive_state = CognitiveGazeState::Thinking;
                }
                DuplexUiEvent::AssistantDelta { delta, .. } => {
                    self.streaming_reply.push_str(&delta);
                    self.cognitive_state = CognitiveGazeState::Speaking;
                }
                DuplexUiEvent::ClauseSpoken { .. } => {
                    self.cognitive_state = CognitiveGazeState::Speaking;
                }
                DuplexUiEvent::TurnComplete {
                    ttft_ms, full_text, ..
                } => {
                    self.last_ttft_ms = Some(ttft_ms);
                    self.llm_status_label = "ONLINE (127.0.0.1:8081)".to_string();
                    self.streaming_reply.clear();
                    if !full_text.is_empty() {
                        self.push_chat_log("AVATAR", full_text);
                    }
                }
                DuplexUiEvent::BargeIn { reason } => {
                    self.streaming_reply.clear();
                    self.status_banner = format!("Barge-In ({reason}) — speaker flushed in <2ms.");
                    self.cognitive_state = if self.duplex.duplex_mic_enabled {
                        CognitiveGazeState::Listening
                    } else {
                        CognitiveGazeState::Attentive
                    };
                }
                DuplexUiEvent::ToolNotice(notice) => {
                    self.push_chat_log("NEXUS/MCP", notice);
                }
                DuplexUiEvent::Error(err) => {
                    self.status_banner = format!("Duplex error: {err}");
                }
            }
        }

        if auto_speaking {
            sensor_frame
                .blendshapes
                .overlay_viseme(auto_viseme, auto_weight);
            self.cognitive_state = CognitiveGazeState::Speaking;
        } else if self.manual_viseme != "sil" {
            sensor_frame
                .blendshapes
                .overlay_viseme(self.manual_viseme, self.manual_viseme_weight);
        } else if self.cognitive_state == CognitiveGazeState::Speaking
            && self.streaming_reply.is_empty()
        {
            self.cognitive_state = if self.duplex.duplex_mic_enabled {
                CognitiveGazeState::Listening
            } else {
                CognitiveGazeState::Attentive
            };
        }

        let speaking = auto_speaking
            || self.manual_viseme != "sil"
            || self.cognitive_state == CognitiveGazeState::Speaking;
        let gaze: GazeKinematicsStep = self.true_gaze.step(
            dt,
            sensor_frame.head_yaw_deg,
            sensor_frame.head_pitch_deg,
            0.0,
            0.0,
            self.cognitive_state,
        );
        self.latest_sensor = sensor_frame;

        let Some(gpu_window) = self.gpu.as_ref().map(|g| Arc::clone(&g.window)) else {
            return;
        };
        let raw_input = self
            .gpu
            .as_mut()
            .unwrap()
            .egui_state
            .take_egui_input(&gpu_window);
        let egui_ctx = self.gpu.as_ref().unwrap().egui_ctx.clone();
        let full_output = egui_ctx.run(raw_input, |ctx| {
            self.draw_ui_and_collect_actions(ctx);
        });

        let Some(gpu) = &mut self.gpu else {
            return;
        };
        gpu.egui_state
            .handle_platform_output(&gpu.window, full_output.platform_output);

        let surface_tex = match gpu.surface.get_current_texture() {
            Ok(frame) => frame,
            Err(wgpu::SurfaceError::Lost | wgpu::SurfaceError::Outdated) => {
                gpu.surface.configure(&gpu.device, &gpu.config);
                return;
            }
            Err(_) => return,
        };
        let view = surface_tex
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());

        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("living_avatar_frame_encoder"),
            });

        gpu.avatar_renderer.render_avatar_pass(
            &gpu.device,
            &gpu.queue,
            &mut encoder,
            &view,
            self.window_mode,
            self.avatar_mode,
            self.latest_sensor.head_yaw_deg,
            self.latest_sensor.head_pitch_deg,
            self.latest_sensor.head_roll_deg,
            &self.latest_sensor.blendshapes,
            &gaze,
            speaking,
        );

        let screen_descriptor = egui_wgpu::ScreenDescriptor {
            size_in_pixels: [gpu.config.width.max(1), gpu.config.height.max(1)],
            pixels_per_point: gpu.window.scale_factor() as f32,
        };
        let clipped_primitives = gpu
            .egui_ctx
            .tessellate(full_output.shapes, full_output.pixels_per_point);

        for (id, delta) in &full_output.textures_delta.set {
            gpu.egui_renderer
                .update_texture(&gpu.device, &gpu.queue, *id, delta);
        }
        gpu.egui_renderer.update_buffers(
            &gpu.device,
            &gpu.queue,
            &mut encoder,
            &clipped_primitives,
            &screen_descriptor,
        );

        {
            let rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("egui_hud_pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            let mut rpass_static = rpass.forget_lifetime();
            gpu.egui_renderer
                .render(&mut rpass_static, &clipped_primitives, &screen_descriptor);
        }

        for id in &full_output.textures_delta.free {
            gpu.egui_renderer.free_texture(id);
        }

        gpu.queue.submit(std::iter::once(encoder.finish()));
        surface_tex.present();
        gpu.window.request_redraw();

        if let Some(ref mut frame_idx) = self.window_smoke_budget {
            *frame_idx += 1;
            let count = *frame_idx;
            if count == 8 {
                self.toggle_window_mode();
            } else if count >= 16 {
                self.toggle_window_mode();
                self.should_exit_smoke = true;
            }
        }
    }
}

impl ApplicationHandler for LivingAvatarApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.gpu.is_some() {
            return;
        }
        let is_overlay = matches!(
            self.window_mode,
            WindowDisplayMode::TransparentCompanionOverlay
        );
        let attrs = Window::default_attributes()
            .with_title("ImpressionCore Native Living Avatar Studio [F11: Companion Overlay]")
            .with_inner_size(LogicalSize::new(1240.0, 780.0))
            .with_transparent(true)
            .with_decorations(!is_overlay);

        let window = Arc::new(
            event_loop
                .create_window(attrs)
                .expect("Failed to create Win32 Living Avatar window"),
        );
        if is_overlay {
            window.set_window_level(WindowLevel::AlwaysOnTop);
        }
        apply_win32_dwm_overlay_glass(&window, is_overlay);

        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
            backends: wgpu::Backends::VULKAN | wgpu::Backends::DX12,
            ..Default::default()
        });
        let surface = instance
            .create_surface(Arc::clone(&window))
            .expect("Failed to create wgpu surface");
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: Some(&surface),
            force_fallback_adapter: false,
        }))
        .expect("No compatible DirectX12/Vulkan GPU adapter found");

        let info = adapter.get_info();
        let adapter_label = format!("{} ({:?})", info.name, info.backend);

        let (device, queue) = pollster::block_on(adapter.request_device(
            &wgpu::DeviceDescriptor {
                label: Some("impression_avatar_gtx1050ti_device"),
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits::default(),
                memory_hints: wgpu::MemoryHints::MemoryUsage,
            },
            None,
        ))
        .expect("Failed to initialize wgpu device");

        let size = window.inner_size();
        let caps = surface.get_capabilities(&adapter);
        let format = caps
            .formats
            .iter()
            .copied()
            .find(wgpu::TextureFormat::is_srgb)
            .unwrap_or(caps.formats[0]);
        let alpha_mode = caps
            .alpha_modes
            .iter()
            .copied()
            .find(|m| {
                matches!(
                    m,
                    wgpu::CompositeAlphaMode::PreMultiplied
                        | wgpu::CompositeAlphaMode::PostMultiplied
                )
            })
            .unwrap_or(caps.alpha_modes[0]);

        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: size.width.max(1),
            height: size.height.max(1),
            present_mode: wgpu::PresentMode::Fifo,
            alpha_mode,
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
        };
        surface.configure(&device, &config);

        let egui_ctx = egui::Context::default();
        configure_sovereign_theme(&egui_ctx);
        let egui_state = egui_winit::State::new(
            egui_ctx.clone(),
            egui::ViewportId::ROOT,
            &window,
            Some(window.scale_factor() as f32),
            None,
            None,
        );
        let egui_renderer = egui_wgpu::Renderer::new(&device, format, None, 1, false);
        let avatar_renderer = DualAvatarWgpuRenderer::new_with_repo_root(
            &device,
            &queue,
            format,
            config.width,
            config.height,
            &self.repo_root,
        );

        self.gpu = Some(GpuWindowContext {
            window,
            surface,
            device,
            queue,
            config,
            adapter_label,
            egui_ctx,
            egui_state,
            egui_renderer,
            avatar_renderer,
        });
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: WindowId,
        event: WindowEvent,
    ) {
        let mut egui_consumed = false;
        if let Some(gpu) = &mut self.gpu {
            let resp = gpu.egui_state.on_window_event(&gpu.window, &event);
            egui_consumed = resp.consumed;
        }

        match event {
            WindowEvent::CloseRequested => {
                self.sensor_bus.stop_to_standby();
                let _ = self
                    .duplex
                    .set_duplex_mic_enabled(false, -1, &self.job_guard);
                event_loop.exit();
            }
            WindowEvent::Resized(new_size) => {
                if new_size.width > 0 && new_size.height > 0 {
                    if let Some(gpu) = &mut self.gpu {
                        gpu.config.width = new_size.width;
                        gpu.config.height = new_size.height;
                        gpu.surface.configure(&gpu.device, &gpu.config);
                        gpu.avatar_renderer
                            .resize(&gpu.device, new_size.width, new_size.height);
                    }
                }
            }
            WindowEvent::KeyboardInput { event: key_ev, .. }
                if key_ev.state == ElementState::Pressed && !key_ev.repeat =>
            {
                let toggle_requested = matches!(key_ev.logical_key, Key::Named(NamedKey::F11))
                    || (matches!(key_ev.logical_key, Key::Named(NamedKey::Escape))
                        && matches!(
                            self.window_mode,
                            WindowDisplayMode::TransparentCompanionOverlay
                        ));
                if toggle_requested {
                    self.toggle_window_mode();
                } else if matches!(key_ev.logical_key, Key::Named(NamedKey::Home))
                    && !self.chat_input_focused
                {
                    if let Some(gpu) = &mut self.gpu {
                        gpu.avatar_renderer.camera_orbit = CameraOrbit::default();
                    }
                }
            }
            WindowEvent::MouseInput {
                state,
                button: MouseButton::Left,
                ..
            } => {
                if state == ElementState::Pressed && !egui_consumed {
                    if matches!(
                        self.window_mode,
                        WindowDisplayMode::TransparentCompanionOverlay
                    ) {
                        if let Some(gpu) = &self.gpu {
                            let _ = gpu.window.drag_window();
                        }
                    } else {
                        self.orbit_dragging = true;
                    }
                } else if state == ElementState::Released {
                    self.orbit_dragging = false;
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                if self.orbit_dragging && !egui_consumed {
                    if let (Some((lx, ly)), Some(gpu)) = (self.last_cursor_pos, &mut self.gpu) {
                        let dx = (position.x - lx) as f32;
                        let dy = (position.y - ly) as f32;
                        gpu.avatar_renderer.camera_orbit.yaw_deg =
                            (gpu.avatar_renderer.camera_orbit.yaw_deg - dx * 0.35)
                                .clamp(-75.0, 75.0);
                        gpu.avatar_renderer.camera_orbit.pitch_deg =
                            (gpu.avatar_renderer.camera_orbit.pitch_deg + dy * 0.25)
                                .clamp(-30.0, 30.0);
                    }
                }
                self.last_cursor_pos = Some((position.x, position.y));
            }
            WindowEvent::MouseWheel { delta, .. } if !egui_consumed => {
                let scroll_y = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y,
                    MouseScrollDelta::PixelDelta(pos) => (pos.y as f32) / 40.0,
                };
                if let Some(gpu) = &mut self.gpu {
                    gpu.avatar_renderer.camera_orbit.distance =
                        (gpu.avatar_renderer.camera_orbit.distance - scroll_y * 0.22)
                            .clamp(2.5, 8.5);
                }
            }
            WindowEvent::RedrawRequested => {
                self.render_frame();
                if self.should_exit_smoke {
                    println!(
                        "  [WIN-OK ] Real Win32 OleInitialize + wgpu + egui CC0 PBR Studio <-> DWM Transparent Overlay rendered 16 live frames cleanly!"
                    );
                    self.sensor_bus.stop_to_standby();
                    event_loop.exit();
                }
            }
            _ => {}
        }
    }
}

// ============================================================================
// HEADLESS PROBE, MCP CHECK & LIVE GTX 1050 Ti GPU RENDER VERIFICATION
// ============================================================================

fn check_asset(label: &str, path: &Path) {
    let status = if path.is_file() || path.is_dir() {
        "READY"
    } else {
        "MISSING"
    };
    println!("  [{status:<7}] {label:<26} -> {}", path.display());
}

fn run_headless_gpu_smoke(repo_root: &Path) -> Result<(), String> {
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
        backends: wgpu::Backends::VULKAN | wgpu::Backends::DX12,
        ..Default::default()
    });
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        compatible_surface: None,
        force_fallback_adapter: false,
    }))
    .ok_or_else(|| "No Vulkan/DX12 GPU adapter available".to_string())?;

    let info = adapter.get_info();
    let (device, queue) = pollster::block_on(adapter.request_device(
        &wgpu::DeviceDescriptor {
            label: Some("headless_smoke_device"),
            required_features: wgpu::Features::empty(),
            required_limits: wgpu::Limits::default(),
            memory_hints: wgpu::MemoryHints::MemoryUsage,
        },
        None,
    ))
    .map_err(|e| format!("request_device failed: {e}"))?;

    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("offscreen_smoke_target"),
        size: wgpu::Extent3d {
            width: 640,
            height: 480,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let view = target.create_view(&wgpu::TextureViewDescriptor::default());

    let mut renderer =
        DualAvatarWgpuRenderer::new_with_repo_root(&device, &queue, format, 640, 480, repo_root);
    let has_cc0 = renderer.has_cc0_human_rig();
    let persona_count = renderer.personas.len();

    let mut gaze_solver = TrueGazeSolver::new();
    let mut bs = ArkIt52Weights::default();
    bs.overlay_viseme("AA", 0.85);
    let gaze = gaze_solver.step(1.0 / 60.0, 8.0, -3.0, 0.0, 0.0, CognitiveGazeState::Speaking);

    let t0 = Instant::now();
    for mode in [
        AvatarRenderMode::Twin3DVrm,
        AvatarRenderMode::PhotorealUvLikeness,
    ] {
        for win_mode in [
            WindowDisplayMode::DesktopStudio,
            WindowDisplayMode::TransparentCompanionOverlay,
        ] {
            let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("smoke_enc"),
            });
            renderer.render_avatar_pass(
                &device, &queue, &mut encoder, &view, win_mode, mode, 8.0, -3.0, 1.5, &bs, &gaze,
                true,
            );
            queue.submit(std::iter::once(encoder.finish()));
        }
    }
    device.poll(wgpu::Maintain::Wait);
    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
    println!(
        "  [GPU-OK ] {} ({:?}) rendered 4 CC0-PBR ({}) + Photoreal ({} personas) passes in {:.2} ms",
        info.name, info.backend, has_cc0, persona_count, elapsed_ms
    );

    if let Some(ref cc0) = renderer.cc0_rig {
        let cfg = renderer.cc0_config.clone();
        let cpu_iters = 5u32;
        let t_cpu = Instant::now();
        for i in 0..cpu_iters {
            let _ = cc0.build_posed_scene(
                &cfg,
                &bs,
                &gaze,
                8.0 + (i as f32),
                -3.0,
                1.5,
                i as f32 * 0.016,
                0.7,
            );
        }
        let cpu_ms = t_cpu.elapsed().as_secs_f64() * 1000.0 / (cpu_iters as f64);

        let gpu_iters = 20u32;
        let t_pose = Instant::now();
        for i in 0..gpu_iters {
            let _ = cc0.build_gpu_skinning_frame(
                &cfg,
                &bs,
                &gaze,
                8.0 + (i as f32) * 0.5,
                -3.0,
                1.5,
                i as f32 * 0.016,
                0.7,
            );
        }
        let pose_ms = t_pose.elapsed().as_secs_f64() * 1000.0 / (gpu_iters as f64);

        let t_gpu = Instant::now();
        for i in 0..gpu_iters {
            let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("gpu_skin_bench_enc"),
            });
            renderer.render_avatar_pass(
                &device,
                &queue,
                &mut encoder,
                &view,
                WindowDisplayMode::DesktopStudio,
                AvatarRenderMode::Twin3DVrm,
                8.0 + (i as f32) * 0.5,
                -3.0,
                1.5,
                &bs,
                &gaze,
                true,
            );
            queue.submit(std::iter::once(encoder.finish()));
        }
        device.poll(wgpu::Maintain::Wait);
        let gpu_ms = t_gpu.elapsed().as_secs_f64() * 1000.0 / (gpu_iters as f64);
        let speedup = if gpu_ms > 1e-4 { cpu_ms / gpu_ms } else { 0.0 };
        println!(
            "  [SKIN-OK] CC0 163-Bone GPU-WGSL={gpu_ms:.2} ms/frame (CPU pose solve {pose_ms:.3} ms) vs Legacy CPU={cpu_ms:.2} ms/frame ({speedup:.1}x speedup)"
        );
    }
    Ok(())
}

fn render_offscreen_preview_png(
    repo_root: &Path,
    out_path: &Path,
    mode: AvatarRenderMode,
) -> Result<(), String> {
    let w = 960u32;
    let h = 768u32;
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
        backends: wgpu::Backends::VULKAN | wgpu::Backends::DX12,
        ..Default::default()
    });
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        compatible_surface: None,
        force_fallback_adapter: false,
    }))
    .ok_or_else(|| "No Vulkan/DX12 GPU adapter available".to_string())?;

    let (device, queue) = pollster::block_on(adapter.request_device(
        &wgpu::DeviceDescriptor {
            label: Some("preview_render_device"),
            required_features: wgpu::Features::empty(),
            required_limits: wgpu::Limits::default(),
            memory_hints: wgpu::MemoryHints::MemoryUsage,
        },
        None,
    ))
    .map_err(|e| format!("request_device failed: {e}"))?;

    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("offscreen_preview_target"),
        size: wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = target.create_view(&wgpu::TextureViewDescriptor::default());

    let mut renderer =
        DualAvatarWgpuRenderer::new_with_repo_root(&device, &queue, format, w, h, repo_root);
    // Center camera for clean standalone preview render
    let mut gaze_solver = TrueGazeSolver::new();
    let mut bs = ArkIt52Weights::default();
    bs.set("mouthSmileLeft", 0.16);
    bs.set("mouthSmileRight", 0.16);
    let gaze = gaze_solver.step(1.0 / 60.0, 2.5, -1.5, 0.0, 0.0, CognitiveGazeState::Attentive);

    // Use TransparentCompanionOverlay shift (0.0 X offset) on opaque target by adjusting target_y slightly
    let bytes_per_row = (w * 4).div_ceil(256) * 256;
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("preview_readback"),
        size: (bytes_per_row * h) as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });

    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("preview_enc"),
    });
    renderer.render_avatar_pass(
        &device,
        &queue,
        &mut encoder,
        &view,
        WindowDisplayMode::DesktopStudio,
        mode,
        2.5,
        -1.5,
        0.0,
        &bs,
        &gaze,
        false,
    );
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture: &target,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &readback,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(bytes_per_row),
                rows_per_image: Some(h),
            },
        },
        wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
    );
    queue.submit(std::iter::once(encoder.finish()));

    let slice = readback.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |res| {
        let _ = tx.send(res);
    });
    device.poll(wgpu::Maintain::Wait);
    rx.recv()
        .map_err(|e| e.to_string())?
        .map_err(|e| format!("Buffer map failed: {e}"))?;

    let mapped = slice.get_mapped_range();
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    for row in 0..h {
        let start = (row * bytes_per_row) as usize;
        let end = start + (w * 4) as usize;
        rgba.extend_from_slice(&mapped[start..end]);
    }
    drop(mapped);
    readback.unmap();

    save_rgba_png(out_path, w, h, &rgba)?;
    println!("  [PNG-OK ] Saved {}x{} GPU render -> {}", w, h, out_path.display());
    Ok(())
}

fn run_cli_probe(
    repo_root: &Path,
    poll_live_frames: usize,
    gpu_smoke: bool,
    mcp_call: Option<(&str, &str)>,
) -> Result<(), String> {
    let scratch_root = PathBuf::from(
        env::var("IMPRESSIONCORE_RUNTIME_ROOT")
            .unwrap_or_else(|_| r"G:\ImpressionCore_Runtime".to_string()),
    );
    println!("========================================================================");
    println!(" ImpressionCore Native Living Avatar Engine v1.3.0 (GPU-WGSL PBR + Duplex)");
    println!("========================================================================");
    let job = Arc::new(Win32KillOnCloseJob::new()?);
    println!("  [READY  ] Win32 Process Containment  -> JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE");

    check_asset("Runtime Scratch (G:\\)", &scratch_root);
    check_asset(
        "Kinect Bridge v3 DLL",
        &repo_root.join("bin").join("kinect_bridge_enhanced.dll"),
    );
    check_asset(
        "UVC + WASAPI + ORT v2 DLL",
        &repo_root.join("bin").join("ic_media_ort_bridge.dll"),
    );
    check_asset(
        "CUDA llama-server.exe",
        &repo_root.join("bin").join("llama").join("llama-server.exe"),
    );
    check_asset(
        "Qwen3-1.7B Q4_K_M GGUF",
        &repo_root.join("models").join("Qwen3-1.7B-Q4_K_M.gguf"),
    );
    check_asset(
        "Zero-Disk Piper VITS",
        &repo_root
            .join("bin")
            .join("piper")
            .join("piper")
            .join("piper.exe"),
    );
    if let Some(cc0_dir) = discover_cc0_human_dir(repo_root) {
        check_asset("CC0 163-Bone Human Rig", &cc0_dir);
    }
    let vault_path = SharedVirtualIdVault::default_db_path(repo_root);
    if vault_path.is_file() {
        match SharedVirtualIdVault::open_or_create(&vault_path)
            .and_then(|v| v.list_identities())
        {
            Ok(ids) => {
                let active = ids.iter().filter(|i| !i.revoked).count();
                println!(
                    "  [READY  ] Shared Virtual ID Vault    -> {} active DID(s) in {}",
                    active,
                    vault_path.display()
                );
            }
            Err(e) => println!("  [WARN   ] Shared Virtual ID Vault    -> {e}"),
        }
    } else {
        println!(
            "  [READY  ] Shared Virtual ID Vault    -> uninitialized ({})",
            vault_path.display()
        );
    }

    let bus = UnifiedSensorBus::discover_passive(repo_root);
    println!(
        "  [STANDBY] Passive Sensor Inventory   -> {} Xbox 360 Kinect v1 | {} UVC cam(s) | {} WASAPI mic(s)",
        bus.kinect_count,
        bus.uvc_cameras.len(),
        bus.wasapi_mics.len()
    );
    for (idx, mname) in &bus.wasapi_mics {
        println!("             Mic #{idx}: {mname}");
    }

    if let Some(mb) = bus.media_bridge() {
        let pref = mb.preferred_wasapi_mic_index();
        println!("  [READY  ] Preferred Auto Mic Index   -> #{pref} (Stereo Mix skipped)");
        let bio = NativeBiometricEngine::initialize(Arc::clone(&mb), repo_root)?;
        println!(
            "  [READY  ] Native ONNX Runtime v{} -> Face 512-D={} | Voice 256-D={} (0 MiB VRAM)",
            bio.ort_version,
            bio.has_face_onnx(),
            bio.has_voice_onnx()
        );
        let duplex = DuplexOrchestrator::new(repo_root.to_path_buf(), Arc::clone(&job), Some(mb));
        println!(
            "  [READY  ] Zero-Disk Piper + WASAPI   -> {} | llama-server: {}",
            duplex.piper_voice_label(),
            if is_llama_server_healthy() {
                "ONLINE"
            } else {
                "STANDBY"
            }
        );
    }

    if let Some((srv, tool)) = mcp_call {
        let out = call_confined_mcp_tool(repo_root, &job, srv, tool, serde_json::json!({}))?;
        println!("  [MCP-OK ] {srv}.{tool} -> {out}");
    }

    if poll_live_frames > 0 {
        let dll_path = repo_root.join("bin").join("kinect_bridge_enhanced.dll");
        let bridge = KinectBridgeV3::load(&dll_path)?;
        if bridge.sensor_count().unwrap_or(0) > 0 {
            bridge
                .open_sensor(0, true)
                .map_err(|rc| format!("NativeSensorOpen failed: 0x{:08X}", rc as u32))?;
            let mut pcm_buf = [0i16; 1600];
            for idx in 0..poll_live_frames {
                std::thread::sleep(Duration::from_millis(33));
                if let Ok(raw) = bridge.poll_frame() {
                    let canon = CanonicalSensorFrame::from_kinect_v3(&raw);
                    let (samples, beam, doa, conf) = bridge
                        .read_audio_pcm16(&mut pcm_buf)
                        .unwrap_or((0, 0.0, 0.0, 0.0));
                    println!(
                        "    frame {:03}: flags=0x{:02X} face={} skel={} depth={:.1}mm pcm16={} beam={:.1}° doa={:.1}°(c={:.2})",
                        idx + 1,
                        raw.frame_flags,
                        canon.face_tracked,
                        canon.skeleton_tracked,
                        canon.depth_liveness_rms_mm,
                        samples,
                        beam,
                        doa,
                        conf
                    );
                }
            }
            bridge.close_sensor();
        }
    }

    if gpu_smoke {
        run_headless_gpu_smoke(repo_root)?;
    }
    println!("========================================================================");
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = env::args().skip(1).collect();
    let repo_root = resolve_repo_root();

    let probe_flag = args.iter().any(|a| a == "--probe");
    let gpu_smoke_flag = args.iter().any(|a| a == "--headless-gpu-smoke");
    let window_smoke_flag = args.iter().any(|a| a == "--window-smoke");
    let poll_live_frames: usize = args
        .windows(2)
        .find(|w| w[0] == "--poll-live")
        .and_then(|w| w[1].parse::<usize>().ok())
        .unwrap_or(0);
    let mcp_call = args
        .windows(3)
        .find(|w| w[0] == "--mcp-call")
        .map(|w| (w[1].as_str(), w[2].as_str()));
    let preview_png = args
        .windows(2)
        .find(|w| w[0] == "--render-preview")
        .map(|w| PathBuf::from(&w[1]));
    let vault_audit = args
        .windows(3)
        .find(|w| w[0] == "--vault-audit-did")
        .map(|w| (PathBuf::from(&w[1]), w[2].clone()));
    let vault_enroll_stdin = args
        .windows(2)
        .find(|w| w[0] == "--vault-enroll-stdin")
        .map(|w| PathBuf::from(&w[1]));

    if let Some((db_path, did)) = vault_audit {
        let vault = SharedVirtualIdVault::open_or_create(&db_path)?;
        let report = vault.audit_did_integrity(&did)?;
        println!("{report}");
        return Ok(());
    }

    if let Some(db_path) = vault_enroll_stdin {
        use std::io::Read as _;
        let mut raw = String::new();
        std::io::stdin().read_to_string(&mut raw)?;
        let req: serde_json::Value = serde_json::from_str(&raw)?;
        let subject = req
            .get("subject_name")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("Native Rust Subject");
        let face: Vec<f32> = req
            .get("face_embedding")
            .and_then(serde_json::Value::as_array)
            .ok_or("missing face_embedding array")?
            .iter()
            .filter_map(serde_json::Value::as_f64)
            .map(|v| v as f32)
            .collect();
        let voice: Option<Vec<f32>> = req
            .get("voiceprint")
            .and_then(serde_json::Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(serde_json::Value::as_f64)
                    .map(|v| v as f32)
                    .collect()
            });
        let vault = SharedVirtualIdVault::open_or_create(&db_path)?;
        let (did, manifest) = vault.enroll_identity(
            subject,
            &face,
            voice.as_deref(),
            "kinect_3d_depth_veto",
        )?;
        println!("{}", serde_json::json!({ "status": "ENROLLED", "did": did, "manifest": manifest }));
        return Ok(());
    }

    if let Some(ref out_png) = preview_png {
        render_offscreen_preview_png(&repo_root, out_png, AvatarRenderMode::Twin3DVrm)?;
        return Ok(());
    }

    if probe_flag || gpu_smoke_flag || poll_live_frames > 0 || mcp_call.is_some() {
        run_cli_probe(&repo_root, poll_live_frames, gpu_smoke_flag, mcp_call)?;
        return Ok(());
    }

    let start_overlay = args.iter().any(|a| a == "--overlay");
    let initial_mode = if start_overlay {
        WindowDisplayMode::TransparentCompanionOverlay
    } else {
        WindowDisplayMode::DesktopStudio
    };

    let event_loop = EventLoop::new()?;
    event_loop.set_control_flow(ControlFlow::Wait);
    let mut app = LivingAvatarApp::new(repo_root, initial_mode, window_smoke_flag)?;
    event_loop.run_app(&mut app)?;
    Ok(())
}
