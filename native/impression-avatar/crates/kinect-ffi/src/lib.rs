//! Safe Rust FFI bindings to `kinect_bridge_enhanced.dll` v3.0 + Win32 Job Object guard
//! + Universal `SensorProvider` trait (Xbox 360 Kinect v1 RGB-D/4-Mic AEC + UVC RGB Camera + Sim).

use std::ffi::{c_char, c_int, c_void, CStr};
use std::mem::{offset_of, size_of};
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::process::Child;

use impression_avatar_core::ArkIt52Weights;

pub const KB_FRAME_HAS_COLOR: u32 = 1 << 0;
pub const KB_FRAME_HAS_DEPTH: u32 = 1 << 1;
pub const KB_FRAME_HAS_SKELETON: u32 = 1 << 2;
pub const KB_FRAME_HAS_FACE: u32 = 1 << 3;
pub const KB_FRAME_HAS_AUDIO: u32 = 1 << 4;

/// Exact 1936-byte C ABI match for `KinectNativeFrameV3` in `kinect_bridge_enhanced.h`.
#[repr(C)]
#[derive(Clone)]
pub struct KinectNativeFrameV3 {
    pub struct_size: u32,
    pub frame_flags: u32,
    pub timestamp_us: u64,
    pub color_width: u32,
    pub color_height: u32,
    pub depth_width: u32,
    pub depth_height: u32,
    pub head_pose: [f32; 7],
    pub animation_units: [f32; 6],
    pub shape_units: [f32; 11],
    pub su_converged: i32,
    pub face_vertex_count: i32,
    pub face_vertices: [f32; 121 * 3],
    pub skeleton_tracked: i32,
    pub skeleton_index: i32,
    pub skeleton_joints: [f32; 20 * 3],
    pub skeleton_states: [i32; 20],
    pub depth_liveness_rms_mm: f32,
    pub audio_beam_deg: f32,
    pub audio_doa_deg: f32,
    pub audio_confidence: f32,
    pub audio_aec_mode: u32,
}

impl Default for KinectNativeFrameV3 {
    fn default() -> Self {
        Self {
            struct_size: size_of::<Self>() as u32,
            frame_flags: 0,
            timestamp_us: 0,
            color_width: 0,
            color_height: 0,
            depth_width: 0,
            depth_height: 0,
            head_pose: [0.0; 7],
            animation_units: [0.0; 6],
            shape_units: [0.0; 11],
            su_converged: 0,
            face_vertex_count: 0,
            face_vertices: [0.0; 121 * 3],
            skeleton_tracked: 0,
            skeleton_index: -1,
            skeleton_joints: [0.0; 20 * 3],
            skeleton_states: [0; 20],
            depth_liveness_rms_mm: 0.0,
            audio_beam_deg: 0.0,
            audio_doa_deg: 0.0,
            audio_confidence: 0.0,
            audio_aec_mode: 0,
        }
    }
}

const _: () = assert!(size_of::<KinectNativeFrameV3>() == 1936);
const _: () = assert!(offset_of!(KinectNativeFrameV3, timestamp_us) == 8);
const _: () = assert!(offset_of!(KinectNativeFrameV3, head_pose) == 32);
const _: () = assert!(offset_of!(KinectNativeFrameV3, audio_aec_mode) == 1932);

#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    fn LoadLibraryExW(lpLibFileName: *const u16, hFile: *mut c_void, dwFlags: u32) -> *mut c_void;
    fn LoadLibraryW(lpLibFileName: *const u16) -> *mut c_void;
    fn GetProcAddress(hModule: *mut c_void, lpProcName: *const u8) -> *mut c_void;
    fn FreeLibrary(hLibModule: *mut c_void) -> i32;

    fn CreateJobObjectW(lpJobAttributes: *mut c_void, lpName: *const u16) -> *mut c_void;
    fn SetInformationJobObject(
        hJob: *mut c_void,
        jobObjectInformationClass: c_int,
        lpJobObjectInformation: *const c_void,
        cbJobObjectInformationLength: u32,
    ) -> i32;
    fn AssignProcessToJobObject(hJob: *mut c_void, hProcess: *mut c_void) -> i32;
    fn CloseHandle(hObject: *mut c_void) -> i32;
}

fn to_wide_null(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain(std::iter::once(0)).collect()
}

// ============================================================================
// WIN32 JOB OBJECT GUARD (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`)
// ============================================================================

#[repr(C)]
#[derive(Default)]
struct IoCounters {
    read_op: u64,
    write_op: u64,
    other_op: u64,
    read_bytes: u64,
    write_bytes: u64,
    other_bytes: u64,
}

#[repr(C)]
#[derive(Default)]
struct JobObjectBasicLimitInformation {
    per_process_user_time_limit: i64,
    per_job_user_time_limit: i64,
    limit_flags: u32,
    minimum_working_set_size: usize,
    maximum_working_set_size: usize,
    active_process_limit: u32,
    affinity: usize,
    priority_class: u32,
    scheduling_class: u32,
}

#[repr(C)]
#[derive(Default)]
struct JobObjectExtendedLimitInformation {
    basic: JobObjectBasicLimitInformation,
    io_info: IoCounters,
    process_memory_limit: usize,
    job_memory_limit: usize,
    peak_process_memory_used: usize,
    peak_job_memory_used: usize,
}

/// Ensures child daemons (`llama-server.exe`, `piper.exe`, MCP tools) never orphan on Windows.
pub struct Win32KillOnCloseJob {
    handle: *mut c_void,
}

unsafe impl Send for Win32KillOnCloseJob {}
unsafe impl Sync for Win32KillOnCloseJob {}

impl Win32KillOnCloseJob {
    const JOB_OBJECT_EXTENDED_LIMIT_INFORMATION: c_int = 9;
    const JOB_OBJECT_LIMIT_BREAKAWAY_OK: u32 = 0x0000_0800;
    const JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE: u32 = 0x0000_2000;

    pub fn new() -> Result<Self, String> {
        unsafe {
            let h_job = CreateJobObjectW(std::ptr::null_mut(), std::ptr::null());
            if h_job.is_null() {
                return Err("CreateJobObjectW returned NULL".to_string());
            }
            let mut info = JobObjectExtendedLimitInformation::default();
            info.basic.limit_flags =
                Self::JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | Self::JOB_OBJECT_LIMIT_BREAKAWAY_OK;
            let ok = SetInformationJobObject(
                h_job,
                Self::JOB_OBJECT_EXTENDED_LIMIT_INFORMATION,
                (&info as *const JobObjectExtendedLimitInformation).cast::<c_void>(),
                size_of::<JobObjectExtendedLimitInformation>() as u32,
            );
            if ok == 0 {
                CloseHandle(h_job);
                return Err("SetInformationJobObject failed".to_string());
            }
            Ok(Self { handle: h_job })
        }
    }

    pub fn assign_child(&self, child: &Child) -> bool {
        use std::os::windows::io::AsRawHandle;
        unsafe { AssignProcessToJobObject(self.handle, child.as_raw_handle()) != 0 }
    }
}

impl Drop for Win32KillOnCloseJob {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe {
                CloseHandle(self.handle);
            }
            self.handle = std::ptr::null_mut();
        }
    }
}

// ============================================================================
// SAFE DYNAMIC FFI LOADER FOR `kinect_bridge_enhanced.dll` v3.0
// ============================================================================

type FnGetBridgeVersion = unsafe extern "C" fn() -> *const c_char;
type FnGetFeatureFlags = unsafe extern "C" fn() -> c_int;
type FnNativeSensorGetCount = unsafe extern "C" fn(*mut i32) -> c_int;
type FnNativeSensorOpen = unsafe extern "C" fn(i32, i32, *const u16) -> c_int;
type FnNativeSensorClose = unsafe extern "C" fn();
type FnNativeSensorIsOpen = unsafe extern "C" fn() -> c_int;
type FnNativeSensorPollFrame = unsafe extern "C" fn(*mut KinectNativeFrameV3) -> c_int;
type FnNativeSensorCopyColorBgra =
    unsafe extern "C" fn(*mut u8, i32, *mut i32, *mut i32) -> c_int;
type FnReadAudioSamplesPcm16 =
    unsafe extern "C" fn(*mut i16, i32, *mut f64, *mut f64, *mut f64) -> c_int;
type FnSetBeamAngle = unsafe extern "C" fn(f64) -> c_int;

pub struct KinectBridgeV3 {
    module: *mut c_void,
    model_dir_wide: Vec<u16>,
    fn_version: FnGetBridgeVersion,
    fn_flags: FnGetFeatureFlags,
    fn_get_count: FnNativeSensorGetCount,
    fn_open: FnNativeSensorOpen,
    fn_close: FnNativeSensorClose,
    fn_is_open: FnNativeSensorIsOpen,
    fn_poll_frame: FnNativeSensorPollFrame,
    fn_copy_color: FnNativeSensorCopyColorBgra,
    fn_read_pcm16: FnReadAudioSamplesPcm16,
    fn_set_beam: FnSetBeamAngle,
}

unsafe impl Send for KinectBridgeV3 {}
unsafe impl Sync for KinectBridgeV3 {}

impl KinectBridgeV3 {
    unsafe fn load_sym<T: Copy>(module: *mut c_void, symbol_nul: &[u8]) -> Result<T, String> {
        let raw = GetProcAddress(module, symbol_nul.as_ptr());
        if raw.is_null() {
            let name = String::from_utf8_lossy(&symbol_nul[..symbol_nul.len().saturating_sub(1)]);
            return Err(format!("Missing DLL export: {name}"));
        }
        Ok(std::mem::transmute_copy::<*mut c_void, T>(&raw))
    }

    pub fn load(dll_path: &Path) -> Result<Self, String> {
        if !dll_path.is_file() {
            return Err(format!("DLL not found: {}", dll_path.display()));
        }
        let parent_dir = dll_path
            .parent()
            .ok_or_else(|| "Invalid DLL parent directory".to_string())?;

        // Ensure trailing backslash for FaceTrackData.dll lookup in FaceTrackLib
        let mut dir_str = parent_dir.to_string_lossy().into_owned();
        if !dir_str.ends_with('\\') {
            dir_str.push('\\');
        }
        let model_dir_wide: Vec<u16> = dir_str.encode_utf16().chain(std::iter::once(0)).collect();
        let dll_wide = to_wide_null(dll_path);

        const LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR: u32 = 0x0000_0100;
        const LOAD_LIBRARY_SEARCH_DEFAULT_DIRS: u32 = 0x0000_1000;

        unsafe {
            let mut module = LoadLibraryExW(
                dll_wide.as_ptr(),
                std::ptr::null_mut(),
                LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS,
            );
            if module.is_null() {
                module = LoadLibraryW(dll_wide.as_ptr());
            }
            if module.is_null() {
                return Err(format!("LoadLibraryExW failed for {}", dll_path.display()));
            }

            let res = (|| -> Result<Self, String> {
                Ok(Self {
                    module,
                    model_dir_wide,
                    fn_version: Self::load_sym(module, b"GetBridgeVersion\0")?,
                    fn_flags: Self::load_sym(module, b"GetFeatureFlags\0")?,
                    fn_get_count: Self::load_sym(module, b"NativeSensorGetCount\0")?,
                    fn_open: Self::load_sym(module, b"NativeSensorOpen\0")?,
                    fn_close: Self::load_sym(module, b"NativeSensorClose\0")?,
                    fn_is_open: Self::load_sym(module, b"NativeSensorIsOpen\0")?,
                    fn_poll_frame: Self::load_sym(module, b"NativeSensorPollFrame\0")?,
                    fn_copy_color: Self::load_sym(module, b"NativeSensorCopyColorBGRA\0")?,
                    fn_read_pcm16: Self::load_sym(module, b"ReadAudioSamplesPCM16\0")?,
                    fn_set_beam: Self::load_sym(module, b"SetBeamAngle\0")?,
                })
            })();

            if res.is_err() {
                FreeLibrary(module);
            }
            res
        }
    }

    pub fn version(&self) -> String {
        unsafe {
            let ptr = (self.fn_version)();
            if ptr.is_null() {
                return "unknown".to_string();
            }
            CStr::from_ptr(ptr).to_string_lossy().into_owned()
        }
    }

    pub fn feature_flags(&self) -> i32 {
        unsafe { (self.fn_flags)() }
    }

    /// Passive boot sensor discovery (`NuiGetSensorCount`) — never opens camera or mic streams.
    pub fn sensor_count(&self) -> Result<i32, i32> {
        let mut count: i32 = 0;
        let rc = unsafe { (self.fn_get_count)(&mut count) };
        if rc == 0 {
            Ok(count)
        } else {
            Err(rc)
        }
    }

    pub fn open_sensor(&self, index: i32, prefer_hardware_aec: bool) -> Result<(), i32> {
        let rc = unsafe {
            (self.fn_open)(
                index,
                i32::from(prefer_hardware_aec),
                self.model_dir_wide.as_ptr(),
            )
        };
        if rc == 0 {
            Ok(())
        } else {
            Err(rc)
        }
    }

    pub fn close_sensor(&self) {
        unsafe {
            (self.fn_close)();
        }
    }

    pub fn is_open(&self) -> bool {
        unsafe { (self.fn_is_open)() != 0 }
    }

    pub fn poll_frame(&self) -> Result<KinectNativeFrameV3, i32> {
        let mut frame = KinectNativeFrameV3::default();
        let rc = unsafe { (self.fn_poll_frame)(&mut frame) };
        if rc == 0 {
            Ok(frame)
        } else {
            Err(rc)
        }
    }

    pub fn copy_color_bgra(&self, out_bgra: &mut [u8]) -> Result<(u32, u32), i32> {
        let mut w = 0i32;
        let mut h = 0i32;
        let rc = unsafe {
            (self.fn_copy_color)(
                out_bgra.as_mut_ptr(),
                out_bgra.len().min(i32::MAX as usize) as i32,
                &mut w,
                &mut h,
            )
        };
        if rc > 0 && w > 0 && h > 0 {
            Ok((w as u32, h as u32))
        } else {
            Err(rc)
        }
    }

    pub fn read_audio_pcm16(&self, out_pcm: &mut [i16]) -> Result<(usize, f64, f64, f64), i32> {
        if out_pcm.is_empty() {
            return Ok((0, 0.0, 0.0, 0.0));
        }
        let mut beam = 0.0f64;
        let mut doa = 0.0f64;
        let mut conf = 0.0f64;
        let rc = unsafe {
            (self.fn_read_pcm16)(
                out_pcm.as_mut_ptr(),
                out_pcm.len().min(i32::MAX as usize) as i32,
                &mut beam,
                &mut doa,
                &mut conf,
            )
        };
        if rc >= 0 {
            Ok((rc as usize, beam, doa, conf))
        } else {
            Err(rc)
        }
    }

    pub fn steer_beam(&self, angle_deg: f64) -> Result<(), i32> {
        let rc = unsafe { (self.fn_set_beam)(angle_deg) };
        if rc == 0 {
            Ok(())
        } else {
            Err(rc)
        }
    }
}

impl Drop for KinectBridgeV3 {
    fn drop(&mut self) {
        if !self.module.is_null() {
            unsafe {
                if (self.fn_is_open)() != 0 {
                    (self.fn_close)();
                }
                FreeLibrary(self.module);
            }
            self.module = std::ptr::null_mut();
        }
    }
}

// ============================================================================
// UNIVERSAL SENSOR ABSTRACTION (Kinect v1 RGB-D + Any Standard RGB Camera + Sim)
// ============================================================================

#[derive(Clone, Debug)]
pub struct CanonicalSensorFrame {
    pub source: &'static str,
    pub timestamp_us: u64,
    pub head_pitch_deg: f32,
    pub head_yaw_deg: f32,
    pub head_roll_deg: f32,
    pub head_translation_m: [f32; 3],
    pub blendshapes: ArkIt52Weights,
    pub face_tracked: bool,
    pub skeleton_tracked: bool,
    pub depth_liveness_rms_mm: f32,
    pub audio_doa_deg: Option<f32>,
    pub audio_confidence: f32,
    pub audio_aec_mode: u32,
}

impl CanonicalSensorFrame {
    pub fn from_kinect_v3(raw: &KinectNativeFrameV3) -> Self {
        let face_tracked = (raw.frame_flags & KB_FRAME_HAS_FACE) != 0;
        let audio_active = (raw.frame_flags & KB_FRAME_HAS_AUDIO) != 0;
        Self {
            source: "kinect_v1_native",
            timestamp_us: raw.timestamp_us,
            head_pitch_deg: raw.head_pose[1],
            head_yaw_deg: raw.head_pose[2],
            head_roll_deg: raw.head_pose[3],
            head_translation_m: [raw.head_pose[4], raw.head_pose[5], raw.head_pose[6]],
            blendshapes: if face_tracked {
                ArkIt52Weights::from_kinect_candide_au6(&raw.animation_units)
            } else {
                ArkIt52Weights::default()
            },
            face_tracked,
            skeleton_tracked: raw.skeleton_tracked != 0,
            depth_liveness_rms_mm: raw.depth_liveness_rms_mm,
            audio_doa_deg: if audio_active { Some(raw.audio_doa_deg) } else { None },
            audio_confidence: raw.audio_confidence,
            audio_aec_mode: raw.audio_aec_mode,
        }
    }
}

pub trait UniversalSensorProvider: Send {
    fn provider_name(&self) -> &'static str;
    fn is_open(&self) -> bool;
    fn poll_canonical_frame(&mut self) -> Option<CanonicalSensorFrame>;
}

#[derive(Default)]
pub struct SimulatedSensorProvider {
    tick: u64,
}

impl UniversalSensorProvider for SimulatedSensorProvider {
    fn provider_name(&self) -> &'static str {
        "simulated_standby"
    }

    fn is_open(&self) -> bool {
        true
    }

    fn poll_canonical_frame(&mut self) -> Option<CanonicalSensorFrame> {
        self.tick += 1;
        let t = (self.tick as f32) * (1.0 / 60.0);
        Some(CanonicalSensorFrame {
            source: "simulated_standby",
            timestamp_us: self.tick * 16_667,
            head_pitch_deg: (t * 0.4).cos() * 1.0,
            head_yaw_deg: (t * 0.6).sin() * 2.0,
            head_roll_deg: 0.0,
            head_translation_m: [0.0, 0.0, 1.15],
            blendshapes: ArkIt52Weights::default(),
            face_tracked: false,
            skeleton_tracked: false,
            depth_liveness_rms_mm: 0.0,
            audio_doa_deg: None,
            audio_confidence: 0.0,
            audio_aec_mode: 0,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn kinect_v3_struct_size_and_win32_job_guard_work() {
        assert_eq!(size_of::<KinectNativeFrameV3>(), 1936);
        let job = Win32KillOnCloseJob::new().expect("Win32 Job Object must initialize");
        let mut child = std::process::Command::new("cmd.exe")
            .args(["/C", "exit", "0"])
            .spawn()
            .expect("spawn cmd");
        let _ = job.assign_child(&child);
        let _ = child.wait();
    }

    #[test]
    fn loads_compiled_kinect_bridge_v3_dll_passively() {
        let dll = PathBuf::from(r"d:\Projects\impressioncore\bin\kinect_bridge_enhanced.dll");
        if !dll.exists() {
            return;
        }
        let bridge = KinectBridgeV3::load(&dll).expect("load kinect_bridge_enhanced.dll v3");
        assert!(bridge.version().contains("v3.0"));
        assert!((bridge.feature_flags() & 0x38) == 0x38);
        assert!(!bridge.is_open(), "Passive probe must never open camera/mic streams");
        let count = bridge.sensor_count().expect("NuiGetSensorCount should succeed");
        assert!(count >= 0);
    }
}
