//! ImpressionCore Standalone Native Living Avatar & Official Virtual ID Engine
//! Milestone 1 Spine: Zero-Python C++20 Kinect Bridge v3 FFI + Win32 Job Containment
//! + 60 Hz TrueGaze/ARKit-52 Rig + Local G:\ Scratch & Runtime Asset Readiness.

use std::env;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use impression_avatar_core::{
    AvatarRenderMode, CognitiveGazeState, TrueGazeSolver, WindowDisplayMode,
};
use impression_kinect_ffi::{
    CanonicalSensorFrame, KinectBridgeV3, SimulatedSensorProvider, UniversalSensorProvider,
    Win32KillOnCloseJob,
};

fn resolve_repo_root() -> PathBuf {
    if let Ok(explicit) = env::var("IMPRESSIONCORE_PROJECT_ROOT") {
        let p = PathBuf::from(explicit);
        if p.is_dir() {
            return p;
        }
    }
    if let Ok(exe) = env::current_exe() {
        for ancestor in exe.ancestors() {
            if ancestor.join("bin").join("kinect_bridge_enhanced.dll").is_file() {
                return ancestor.to_path_buf();
            }
        }
    }
    PathBuf::from(r"d:\Projects\impressioncore")
}

fn check_asset(label: &str, path: &Path) {
    let status = if path.is_file() || path.is_dir() {
        "READY"
    } else {
        "MISSING"
    };
    println!("  [{status:<7}] {label:<26} -> {}", path.display());
}

fn run_kinematics_benchmark() -> (f64, [f32; 3]) {
    let mut gaze = TrueGazeSolver::new();
    let start = Instant::now();
    let mut last_vec = [0.0f32; 3];
    for step_idx in 0..6_000 {
        let t = (step_idx as f32) * (1.0 / 60.0);
        let head_yaw = (t * 1.4).sin() * 14.0;
        let head_pitch = (t * 0.9).cos() * 6.0;
        let state = if step_idx % 240 < 60 {
            CognitiveGazeState::Thinking
        } else {
            CognitiveGazeState::Attentive
        };
        let out = gaze.step(1.0 / 60.0, head_yaw, head_pitch, 0.0, 0.0, state);
        last_vec = out.gaze_vector;
    }
    let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
    (elapsed_ms, last_vec)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = env::args().skip(1).collect();
    let probe_only = args.iter().any(|a| a == "--probe") || args.is_empty();
    let poll_live_frames: usize = args
        .windows(2)
        .find(|w| w[0] == "--poll-live")
        .and_then(|w| w[1].parse::<usize>().ok())
        .unwrap_or(0);

    let repo_root = resolve_repo_root();
    let scratch_root = PathBuf::from(
        env::var("IMPRESSIONCORE_RUNTIME_ROOT")
            .unwrap_or_else(|_| r"G:\ImpressionCore_Runtime".to_string()),
    );

    println!("========================================================================");
    println!(" ImpressionCore Native Living Avatar Engine v0.1.0 (Rust Spine + C++20)");
    println!("========================================================================");
    println!(
        "  Modes Ready   : {:?} + {:?} | {:?} <-> {:?}",
        AvatarRenderMode::Twin3DVrm,
        AvatarRenderMode::PhotorealUvLikeness,
        WindowDisplayMode::DesktopStudio,
        WindowDisplayMode::DesktopStudio.toggle()
    );

    let _job_guard = Win32KillOnCloseJob::new()
        .map_err(|e| format!("Win32 Job Object initialization failed: {e}"))?;
    println!("  [READY  ] Win32 Process Containment  -> JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE");

    check_asset("Runtime Scratch (G:\\)", &scratch_root);
    check_asset(
        "Kinect Bridge v3 DLL",
        &repo_root.join("bin").join("kinect_bridge_enhanced.dll"),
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
        "Zero-VRAM Piper VITS",
        &repo_root.join("bin").join("piper").join("piper").join("piper.exe"),
    );
    check_asset(
        "Native ONNX Runtime DLL",
        &repo_root
            .join("bin")
            .join("piper")
            .join("piper")
            .join("onnxruntime.dll"),
    );
    check_asset(
        "ArcFace 512-D ONNX",
        &repo_root.join("static").join("biometrics").join("w600k_mbf.onnx"),
    );
    check_asset(
        "WeSpeaker Voice ONNX",
        &repo_root
            .join("static")
            .join("biometrics")
            .join("voxceleb_resnet34_LM.onnx"),
    );

    let dll_path = repo_root.join("bin").join("kinect_bridge_enhanced.dll");
    match KinectBridgeV3::load(&dll_path) {
        Ok(bridge) => {
            let count = bridge.sensor_count().unwrap_or(0);
            println!(
                "  [READY  ] C++ FFI Bridge             -> {} (flags=0x{:02X})",
                bridge.version(),
                bridge.feature_flags()
            );
            println!(
                "  [STANDBY] Passive Kinect Discovery   -> {} Xbox 360 Kinect v1 sensor(s) ready (streams OFF until explicit start)",
                count
            );

            if poll_live_frames > 0 && count > 0 {
                println!(
                    "  [LIVE   ] Explicit --poll-live {poll_live_frames} requested: opening Kinect v1 RGB-D + 4-Mic AEC..."
                );
                bridge
                    .open_sensor(0, true)
                    .map_err(|rc| format!("NativeSensorOpen failed: 0x{:08X}", rc as u32))?;
                let mut pcm_buf = [0i16; 1600];
                for idx in 0..poll_live_frames {
                    std::thread::sleep(Duration::from_millis(33));
                    if let Ok(raw) = bridge.poll_frame() {
                        let canon = CanonicalSensorFrame::from_kinect_v3(&raw);
                        let (samples, beam, doa, conf) =
                            bridge.read_audio_pcm16(&mut pcm_buf).unwrap_or((0, 0.0, 0.0, 0.0));
                        println!(
                            "    frame {:03}: flags=0x{:02X} face={} skel={} depth_rms={:.1}mm pcm16={} beam={:.1}deg doa={:.1}deg(conf={:.2}) aec_mode={}",
                            idx + 1,
                            raw.frame_flags,
                            canon.face_tracked,
                            canon.skeleton_tracked,
                            canon.depth_liveness_rms_mm,
                            samples,
                            beam,
                            doa,
                            conf,
                            canon.audio_aec_mode
                        );
                    }
                }
                bridge.close_sensor();
                println!("  [CLOSED ] Kinect v1 sensor streams shut down cleanly.");
            }
        }
        Err(err) => {
            println!("  [FALLBACK] Kinect v3 DLL unavailable ({err}); using Universal RGB/Sim bus.");
            let mut sim = SimulatedSensorProvider::default();
            let _ = sim.poll_canonical_frame();
        }
    }

    if probe_only {
        let (bench_ms, gaze_vec) = run_kinematics_benchmark();
        println!(
            "  [BENCH  ] 6,000 TrueGaze 60Hz steps  -> {:.3} ms total ({:.4} us/frame, gaze=[{:.3}, {:.3}, {:.3}])",
            bench_ms,
            (bench_ms * 1000.0) / 6000.0,
            gaze_vec[0],
            gaze_vec[1],
            gaze_vec[2]
        );
    }
    println!("========================================================================");
    Ok(())
}
