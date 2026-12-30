//! ImpressionCore Universal UVC RGB Camera, Native `onnxruntime.dll` Biometrics, & Windows DPAPI
//! - Safe Rust FFI over `ic_media_ort_bridge.dll` (MediaFoundation UVC + ORT v14 CPU sessions)
//! - Tight-crop 112x112 ArcFace 512-D (`w600k_mbf.onnx`) & 80-Mel STFT WeSpeaker 256-D (`voxceleb_resnet34_LM.onnx`)
//! - Unified Sensor Bus combining Xbox 360 Kinect v1 RGB-D/4-Mic AEC + Any UVC RGB Camera + Standby
//! - Native Windows `CryptProtectData` / `CryptUnprotectData` DPAPI key sealing

use std::f32::consts::PI;
use std::ffi::{c_char, c_int, c_void, CStr};
use std::mem::{offset_of, size_of};
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use impression_avatar_core::{ArkIt52Weights, ARKIT_52_COUNT};
use impression_kinect_ffi::{
    CanonicalSensorFrame, KinectBridgeV3, SimulatedSensorProvider, UniversalSensorProvider,
};

pub mod virtual_id_vault;
pub use virtual_id_vault::{
    SharedVirtualIdVault, VaultIdentitySummary, VaultVerificationResult,
};

/// Canonical InsightFace / ArcFace 112x112 5-point facial template:
/// `[left_eye, right_eye, nose_tip, left_mouth_corner, right_mouth_corner]`.
pub const ARCFACE_REF_5PTS: [[f32; 2]; 5] = [
    [38.2946, 51.6963],
    [73.5318, 51.5014],
    [56.0252, 71.7366],
    [41.5493, 92.3655],
    [70.7299, 92.2041],
];

/// Closed-form orientation-preserving 2D Umeyama similarity transform `[a, -b, tx, b, a, ty]`
/// mapping 5 source facial landmarks onto `ARCFACE_REF_5PTS` (`112x112`).
pub fn estimate_umeyama_similarity_2d(src_5pts: [[f32; 2]; 5]) -> Result<[f32; 6], String> {
    let mut sx_mean = 0.0f64;
    let mut sy_mean = 0.0f64;
    let mut dx_mean = 0.0f64;
    let mut dy_mean = 0.0f64;
    for i in 0..5 {
        let [sx, sy] = src_5pts[i];
        if !sx.is_finite() || !sy.is_finite() {
            return Err("Non-finite facial landmark coordinate".to_string());
        }
        sx_mean += sx as f64;
        sy_mean += sy as f64;
        dx_mean += ARCFACE_REF_5PTS[i][0] as f64;
        dy_mean += ARCFACE_REF_5PTS[i][1] as f64;
    }
    sx_mean /= 5.0;
    sy_mean /= 5.0;
    dx_mean /= 5.0;
    dy_mean /= 5.0;

    let mut var_src = 0.0f64;
    let mut num_a = 0.0f64;
    let mut num_b = 0.0f64;
    for i in 0..5 {
        let px = src_5pts[i][0] as f64 - sx_mean;
        let py = src_5pts[i][1] as f64 - sy_mean;
        let qx = ARCFACE_REF_5PTS[i][0] as f64 - dx_mean;
        let qy = ARCFACE_REF_5PTS[i][1] as f64 - dy_mean;
        var_src += px * px + py * py;
        num_a += px * qx + py * qy;
        num_b += px * qy - py * qx;
    }
    if var_src <= 1e-8 {
        return Err("Degenerate source landmarks (zero variance)".to_string());
    }
    let a = num_a / var_src;
    let b = num_b / var_src;
    if (a * a + b * b) <= 1e-12 {
        return Err("Degenerate similarity scale".to_string());
    }
    let tx = dx_mean - (a * sx_mean - b * sy_mean);
    let ty = dy_mean - (b * sx_mean + a * sy_mean);
    Ok([a as f32, -b as f32, tx as f32, b as f32, a as f32, ty as f32])
}

/// Exact 264-byte C ABI match for `UvcRgbAnalysisV1` in `ic_media_ort_bridge.h`.
#[repr(C)]
#[derive(Clone, Debug)]
pub struct UvcRgbAnalysisV1 {
    pub struct_size: u32,
    pub face_detected: i32,
    pub face_bbox: [i32; 4],
    pub head_pose: [f32; 6],
    pub arkit_52: [f32; ARKIT_52_COUNT],
    pub texture_liveness: f32,
    pub confidence: f32,
}

impl Default for UvcRgbAnalysisV1 {
    fn default() -> Self {
        Self {
            struct_size: size_of::<Self>() as u32,
            face_detected: 0,
            face_bbox: [0; 4],
            head_pose: [0.0, 0.0, 0.0, 0.0, 0.0, 1.0],
            arkit_52: [0.0; ARKIT_52_COUNT],
            texture_liveness: 0.0,
            confidence: 0.0,
        }
    }
}

const _: () = assert!(size_of::<UvcRgbAnalysisV1>() == 264);
const _: () = assert!(offset_of!(UvcRgbAnalysisV1, arkit_52) == 48);
const _: () = assert!(offset_of!(UvcRgbAnalysisV1, confidence) == 260);

#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    fn LoadLibraryW(lpLibFileName: *const u16) -> *mut c_void;
    fn GetProcAddress(hModule: *mut c_void, lpProcName: *const u8) -> *mut c_void;
    fn FreeLibrary(hLibModule: *mut c_void) -> i32;
    fn LocalFree(hMem: *mut c_void) -> *mut c_void;
}

#[repr(C)]
struct CryptoApiBlob {
    cb_data: u32,
    pb_data: *mut u8,
}

#[cfg(windows)]
#[link(name = "crypt32")]
extern "system" {
    fn CryptProtectData(
        pDataIn: *const CryptoApiBlob,
        szDataDescr: *const u16,
        pOptionalEntropy: *const CryptoApiBlob,
        pvReserved: *mut c_void,
        pPromptStruct: *mut c_void,
        dwFlags: u32,
        pDataOut: *mut CryptoApiBlob,
    ) -> i32;

    fn CryptUnprotectData(
        pDataIn: *const CryptoApiBlob,
        ppszDataDescr: *mut *mut u16,
        pOptionalEntropy: *const CryptoApiBlob,
        pvReserved: *mut c_void,
        pPromptStruct: *mut c_void,
        dwFlags: u32,
        pDataOut: *mut CryptoApiBlob,
    ) -> i32;
}

fn to_wide_null(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain(std::iter::once(0)).collect()
}

// ============================================================================
// WINDOWS DPAPI SEALER (Compatible with `OfficialVirtualIDVault` entropy)
// ============================================================================

pub const VIRTUAL_ID_DPAPI_ENTROPY: &[u8] = b"ImpressionCore.OfficialVirtualID.v1";
const CRYPTPROTECT_UI_FORBIDDEN: u32 = 0x01;

pub fn dpapi_protect(plaintext: &[u8]) -> Result<Vec<u8>, String> {
    let mut in_buf = plaintext.to_vec();
    let mut ent_buf = VIRTUAL_ID_DPAPI_ENTROPY.to_vec();
    let in_blob = CryptoApiBlob {
        cb_data: in_buf.len() as u32,
        pb_data: in_buf.as_mut_ptr(),
    };
    let ent_blob = CryptoApiBlob {
        cb_data: ent_buf.len() as u32,
        pb_data: ent_buf.as_mut_ptr(),
    };
    let mut out_blob = CryptoApiBlob {
        cb_data: 0,
        pb_data: std::ptr::null_mut(),
    };
    let descr: Vec<u16> = "ImpressionCoreVirtualID\0".encode_utf16().collect();
    unsafe {
        let ok = CryptProtectData(
            &in_blob,
            descr.as_ptr(),
            &ent_blob,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        );
        if ok == 0 || out_blob.pb_data.is_null() {
            return Err("CryptProtectData failed".to_string());
        }
        let sealed = std::slice::from_raw_parts(out_blob.pb_data, out_blob.cb_data as usize).to_vec();
        LocalFree(out_blob.pb_data.cast::<c_void>());
        Ok(sealed)
    }
}

pub fn dpapi_unprotect(sealed: &[u8]) -> Result<Vec<u8>, String> {
    let mut in_buf = sealed.to_vec();
    let mut ent_buf = VIRTUAL_ID_DPAPI_ENTROPY.to_vec();
    let in_blob = CryptoApiBlob {
        cb_data: in_buf.len() as u32,
        pb_data: in_buf.as_mut_ptr(),
    };
    let ent_blob = CryptoApiBlob {
        cb_data: ent_buf.len() as u32,
        pb_data: ent_buf.as_mut_ptr(),
    };
    let mut out_blob = CryptoApiBlob {
        cb_data: 0,
        pb_data: std::ptr::null_mut(),
    };
    unsafe {
        let ok = CryptUnprotectData(
            &in_blob,
            std::ptr::null_mut(),
            &ent_blob,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        );
        if ok == 0 || out_blob.pb_data.is_null() {
            return Err("CryptUnprotectData failed".to_string());
        }
        let plain = std::slice::from_raw_parts(out_blob.pb_data, out_blob.cb_data as usize).to_vec();
        LocalFree(out_blob.pb_data.cast::<c_void>());
        Ok(plain)
    }
}

// ============================================================================
// SAFE DYNAMIC LOADER FOR `ic_media_ort_bridge.dll`
// ============================================================================

type FnUvcGetCameraCount = unsafe extern "C" fn(*mut i32) -> c_int;
type FnUvcGetCameraNameUtf8 = unsafe extern "C" fn(i32, *mut c_char, i32) -> c_int;
type FnUvcOpenCamera = unsafe extern "C" fn(i32, i32, i32) -> c_int;
type FnUvcCloseCamera = unsafe extern "C" fn();
type FnUvcIsCameraOpen = unsafe extern "C" fn() -> c_int;
type FnUvcPollFrameBgra =
    unsafe extern "C" fn(*mut u8, i32, *mut i32, *mut i32, *mut u64) -> c_int;
type FnUvcAnalyzeBgra =
    unsafe extern "C" fn(*const u8, i32, i32, i32, *mut UvcRgbAnalysisV1) -> c_int;

type FnOrtInit = unsafe extern "C" fn(*const u16) -> c_int;
type FnOrtGetVersion = unsafe extern "C" fn() -> *const c_char;
type FnOrtCreateSession = unsafe extern "C" fn(*const u16, i32, *mut u64) -> c_int;
type FnOrtDestroySession = unsafe extern "C" fn(u64);
type FnOrtRunFloat32 = unsafe extern "C" fn(
    u64,
    *const f32,
    i64,
    *const i64,
    i32,
    *mut f32,
    i64,
    *mut i64,
) -> c_int;
type FnOrtGetLastError = unsafe extern "C" fn() -> *const c_char;

type FnAudioOutOpen = unsafe extern "C" fn(i32) -> c_int;
type FnAudioOutQueuePcm16 = unsafe extern "C" fn(*const i16, i32) -> c_int;
type FnAudioOutFlushBargeIn = unsafe extern "C" fn();
type FnAudioOutGetStatus = unsafe extern "C" fn(*mut i32, *mut i32, *mut f32) -> c_int;
type FnAudioOutClose = unsafe extern "C" fn();

type FnWasapiMicGetCount = unsafe extern "C" fn(*mut i32) -> c_int;
type FnWasapiMicGetNameUtf8 = unsafe extern "C" fn(i32, *mut c_char, i32) -> c_int;
type FnWasapiMicGetActiveNameUtf8 = unsafe extern "C" fn(*mut c_char, i32) -> c_int;
type FnWasapiMicOpenDevice = unsafe extern "C" fn(i32, i32) -> c_int;
type FnWasapiMicOpen = unsafe extern "C" fn(i32) -> c_int;
type FnWasapiMicReadPcm16 = unsafe extern "C" fn(*mut i16, i32, *mut f32) -> c_int;
type FnWasapiMicClose = unsafe extern "C" fn();

pub struct MediaOrtBridge {
    module: *mut c_void,
    fn_uvc_count: FnUvcGetCameraCount,
    fn_uvc_name: FnUvcGetCameraNameUtf8,
    fn_uvc_open: FnUvcOpenCamera,
    fn_uvc_close: FnUvcCloseCamera,
    fn_uvc_is_open: FnUvcIsCameraOpen,
    fn_uvc_poll: FnUvcPollFrameBgra,
    fn_uvc_analyze: FnUvcAnalyzeBgra,
    fn_ort_init: FnOrtInit,
    fn_ort_ver: FnOrtGetVersion,
    fn_ort_create: FnOrtCreateSession,
    fn_ort_destroy: FnOrtDestroySession,
    fn_ort_run: FnOrtRunFloat32,
    fn_ort_err: FnOrtGetLastError,
    fn_audio_open: FnAudioOutOpen,
    fn_audio_queue: FnAudioOutQueuePcm16,
    fn_audio_flush: FnAudioOutFlushBargeIn,
    fn_audio_status: FnAudioOutGetStatus,
    fn_audio_close: FnAudioOutClose,
    fn_mic_count: FnWasapiMicGetCount,
    fn_mic_name: FnWasapiMicGetNameUtf8,
    fn_mic_active_name: FnWasapiMicGetActiveNameUtf8,
    fn_mic_open_dev: FnWasapiMicOpenDevice,
    fn_mic_open: FnWasapiMicOpen,
    fn_mic_read: FnWasapiMicReadPcm16,
    fn_mic_close: FnWasapiMicClose,
}

unsafe impl Send for MediaOrtBridge {}
unsafe impl Sync for MediaOrtBridge {}

impl MediaOrtBridge {
    unsafe fn sym<T: Copy>(module: *mut c_void, name: &[u8]) -> Result<T, String> {
        let ptr = GetProcAddress(module, name.as_ptr());
        if ptr.is_null() {
            let label = String::from_utf8_lossy(&name[..name.len().saturating_sub(1)]);
            return Err(format!("Missing ic_media_ort_bridge export: {label}"));
        }
        Ok(std::mem::transmute_copy::<*mut c_void, T>(&ptr))
    }

    pub fn load(dll_path: &Path) -> Result<Arc<Self>, String> {
        if !dll_path.is_file() {
            return Err(format!("Bridge DLL missing: {}", dll_path.display()));
        }
        let wide = to_wide_null(dll_path);
        unsafe {
            let module = LoadLibraryW(wide.as_ptr());
            if module.is_null() {
                return Err(format!("LoadLibraryW failed for {}", dll_path.display()));
            }
            let loaded = (|| -> Result<Self, String> {
                Ok(Self {
                    module,
                    fn_uvc_count: Self::sym(module, b"UvcGetCameraCount\0")?,
                    fn_uvc_name: Self::sym(module, b"UvcGetCameraNameUtf8\0")?,
                    fn_uvc_open: Self::sym(module, b"UvcOpenCamera\0")?,
                    fn_uvc_close: Self::sym(module, b"UvcCloseCamera\0")?,
                    fn_uvc_is_open: Self::sym(module, b"UvcIsCameraOpen\0")?,
                    fn_uvc_poll: Self::sym(module, b"UvcPollFrameBGRA\0")?,
                    fn_uvc_analyze: Self::sym(module, b"UvcAnalyzeFaceAndBlendshapesBGRA\0")?,
                    fn_ort_init: Self::sym(module, b"OrtBridgeInit\0")?,
                    fn_ort_ver: Self::sym(module, b"OrtBridgeGetVersion\0")?,
                    fn_ort_create: Self::sym(module, b"OrtBridgeCreateSession\0")?,
                    fn_ort_destroy: Self::sym(module, b"OrtBridgeDestroySession\0")?,
                    fn_ort_run: Self::sym(module, b"OrtBridgeRunFloat32\0")?,
                    fn_ort_err: Self::sym(module, b"OrtBridgeGetLastError\0")?,
                    fn_audio_open: Self::sym(module, b"AudioOutOpen\0")?,
                    fn_audio_queue: Self::sym(module, b"AudioOutQueuePcm16\0")?,
                    fn_audio_flush: Self::sym(module, b"AudioOutFlushBargeIn\0")?,
                    fn_audio_status: Self::sym(module, b"AudioOutGetStatus\0")?,
                    fn_audio_close: Self::sym(module, b"AudioOutClose\0")?,
                    fn_mic_count: Self::sym(module, b"WasapiMicGetCount\0")?,
                    fn_mic_name: Self::sym(module, b"WasapiMicGetNameUtf8\0")?,
                    fn_mic_active_name: Self::sym(module, b"WasapiMicGetActiveNameUtf8\0")?,
                    fn_mic_open_dev: Self::sym(module, b"WasapiMicOpenDevice\0")?,
                    fn_mic_open: Self::sym(module, b"WasapiMicOpen\0")?,
                    fn_mic_read: Self::sym(module, b"WasapiMicReadPcm16\0")?,
                    fn_mic_close: Self::sym(module, b"WasapiMicClose\0")?,
                })
            })();
            match loaded {
                Ok(bridge) => Ok(Arc::new(bridge)),
                Err(err) => {
                    FreeLibrary(module);
                    Err(err)
                }
            }
        }
    }

    pub fn enumerate_uvc_cameras(&self) -> Vec<(i32, String)> {
        let mut count: i32 = 0;
        let rc = unsafe { (self.fn_uvc_count)(&mut count) };
        if rc != 0 || count <= 0 {
            return Vec::new();
        }
        let mut list = Vec::with_capacity(count as usize);
        for idx in 0..count {
            let mut buf = [0u8; 256];
            let ok = unsafe {
                (self.fn_uvc_name)(idx, buf.as_mut_ptr().cast::<c_char>(), buf.len() as i32)
            };
            let name = if ok == 0 {
                let nul = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
                String::from_utf8_lossy(&buf[..nul]).into_owned()
            } else {
                format!("UVC RGB Camera #{idx}")
            };
            list.push((idx, name));
        }
        list
    }

    pub fn open_uvc_camera(&self, index: i32, width: i32, height: i32) -> Result<(), i32> {
        let rc = unsafe { (self.fn_uvc_open)(index, width, height) };
        if rc == 0 {
            Ok(())
        } else {
            Err(rc)
        }
    }

    pub fn close_uvc_camera(&self) {
        unsafe {
            (self.fn_uvc_close)();
        }
    }

    pub fn is_uvc_open(&self) -> bool {
        unsafe { (self.fn_uvc_is_open)() != 0 }
    }

    pub fn poll_uvc_bgra(&self, out_bgra: &mut [u8]) -> Result<Option<(u32, u32, u64)>, i32> {
        let mut w: i32 = 0;
        let mut h: i32 = 0;
        let mut ts: u64 = 0;
        let rc = unsafe {
            (self.fn_uvc_poll)(
                out_bgra.as_mut_ptr(),
                out_bgra.len().min(i32::MAX as usize) as i32,
                &mut w,
                &mut h,
                &mut ts,
            )
        };
        if rc > 0 {
            Ok(Some((w as u32, h as u32, ts)))
        } else if rc == 0 {
            Ok(None)
        } else {
            Err(rc)
        }
    }

    pub fn analyze_bgra(
        &self,
        bgra: &[u8],
        width: u32,
        height: u32,
    ) -> Result<UvcRgbAnalysisV1, i32> {
        let stride = (width * 4) as i32;
        if bgra.len() < (width as usize) * (height as usize) * 4 {
            return Err(-1);
        }
        let mut out = UvcRgbAnalysisV1::default();
        let rc = unsafe {
            (self.fn_uvc_analyze)(bgra.as_ptr(), width as i32, height as i32, stride, &mut out)
        };
        if rc == 0 {
            Ok(out)
        } else {
            Err(rc)
        }
    }

    pub fn init_ort(&self, ort_dll_path: &Path) -> Result<String, String> {
        let wide = to_wide_null(ort_dll_path);
        let rc = unsafe { (self.fn_ort_init)(wide.as_ptr()) };
        if rc < 0 {
            return Err(format!("OrtBridgeInit failed ({rc}): {}", self.ort_last_error()));
        }
        Ok(self.ort_version())
    }

    pub fn ort_version(&self) -> String {
        unsafe {
            let p = (self.fn_ort_ver)();
            if p.is_null() {
                "unknown".to_string()
            } else {
                CStr::from_ptr(p).to_string_lossy().into_owned()
            }
        }
    }

    pub fn ort_last_error(&self) -> String {
        unsafe {
            let p = (self.fn_ort_err)();
            if p.is_null() {
                String::new()
            } else {
                CStr::from_ptr(p).to_string_lossy().into_owned()
            }
        }
    }

    pub fn audio_out_open(&self, sample_rate_hz: i32) -> Result<(), i32> {
        let rc = unsafe { (self.fn_audio_open)(sample_rate_hz) };
        if rc == 0 {
            Ok(())
        } else {
            Err(rc)
        }
    }

    pub fn audio_out_queue_pcm16(&self, samples: &[i16]) -> Result<usize, i32> {
        if samples.is_empty() {
            return Ok(0);
        }
        let rc = unsafe {
            (self.fn_audio_queue)(
                samples.as_ptr(),
                samples.len().min(i32::MAX as usize) as i32,
            )
        };
        if rc >= 0 {
            Ok(rc as usize)
        } else {
            Err(rc)
        }
    }

    pub fn audio_out_flush_barge_in(&self) {
        unsafe {
            (self.fn_audio_flush)();
        }
    }

    pub fn audio_out_status(&self) -> (bool, i32, f32) {
        let mut playing = 0i32;
        let mut queued_ms = 0i32;
        let mut rms = 0.0f32;
        unsafe {
            let _ = (self.fn_audio_status)(&mut playing, &mut queued_ms, &mut rms);
        }
        (playing != 0, queued_ms, rms)
    }

    pub fn audio_out_close(&self) {
        unsafe {
            (self.fn_audio_close)();
        }
    }

    pub fn enumerate_wasapi_mics(&self) -> Vec<(i32, String)> {
        let mut count: i32 = 0;
        let rc = unsafe { (self.fn_mic_count)(&mut count) };
        if rc != 0 || count <= 0 {
            return Vec::new();
        }
        let mut list = Vec::with_capacity(count as usize);
        for idx in 0..count {
            let mut buf = [0u8; 256];
            let ok = unsafe {
                (self.fn_mic_name)(idx, buf.as_mut_ptr().cast::<c_char>(), buf.len() as i32)
            };
            let name = if ok == 0 {
                let nul = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
                String::from_utf8_lossy(&buf[..nul]).into_owned()
            } else {
                format!("Microphone #{idx}")
            };
            list.push((idx, name));
        }
        list
    }

    pub fn preferred_wasapi_mic_index(&self) -> i32 {
        let mics = self.enumerate_wasapi_mics();
        let mut best_idx = -1i32;
        let mut best_score = -9999i32;
        for (idx, name) in mics {
            let low = name.to_ascii_lowercase();
            let score = if low.contains("stereo mix")
                || low.contains("what u hear")
                || low.contains("loopback")
            {
                -500
            } else {
                let mut s = 10;
                if low.contains("kinect") {
                    s += 200;
                }
                if low.contains("microphone array") {
                    s += 100;
                }
                if low.contains("microphone") || low.contains("headset") {
                    s += 50;
                }
                s
            };
            if score > best_score {
                best_score = score;
                best_idx = idx;
            }
        }
        best_idx
    }

    pub fn wasapi_active_mic_name(&self) -> String {
        let mut buf = [0u8; 256];
        let ok = unsafe {
            (self.fn_mic_active_name)(buf.as_mut_ptr().cast::<c_char>(), buf.len() as i32)
        };
        if ok == 0 {
            let nul = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
            String::from_utf8_lossy(&buf[..nul]).into_owned()
        } else {
            String::new()
        }
    }

    pub fn wasapi_mic_open_device(&self, device_index: i32, sample_rate_hz: i32) -> Result<(), i32> {
        let rc = unsafe { (self.fn_mic_open_dev)(device_index, sample_rate_hz) };
        if rc == 0 {
            Ok(())
        } else {
            Err(rc)
        }
    }

    pub fn wasapi_mic_open(&self, sample_rate_hz: i32) -> Result<(), i32> {
        let rc = unsafe { (self.fn_mic_open)(sample_rate_hz) };
        if rc == 0 {
            Ok(())
        } else {
            Err(rc)
        }
    }

    pub fn wasapi_mic_read_pcm16(&self, out_samples: &mut [i16]) -> Result<(usize, f32), i32> {
        if out_samples.is_empty() {
            return Ok((0, 0.0));
        }
        let mut rms = 0.0f32;
        let rc = unsafe {
            (self.fn_mic_read)(
                out_samples.as_mut_ptr(),
                out_samples.len().min(i32::MAX as usize) as i32,
                &mut rms,
            )
        };
        if rc >= 0 {
            Ok((rc as usize, rms))
        } else {
            Err(rc)
        }
    }

    pub fn wasapi_mic_close(&self) {
        unsafe {
            (self.fn_mic_close)();
        }
    }
}

impl Drop for MediaOrtBridge {
    fn drop(&mut self) {
        if !self.module.is_null() {
            unsafe {
                (self.fn_mic_close)();
                (self.fn_audio_close)();
                if (self.fn_uvc_is_open)() != 0 {
                    (self.fn_uvc_close)();
                }
                FreeLibrary(self.module);
            }
            self.module = std::ptr::null_mut();
        }
    }
}

// ============================================================================
// NATIVE CPU ONNX SESSION & BIOMETRIC ENCODERS (512-D FACE + 256-D VOICE)
// ============================================================================

pub struct OrtCpuSession {
    bridge: Arc<MediaOrtBridge>,
    handle: u64,
}

impl OrtCpuSession {
    pub fn load(bridge: Arc<MediaOrtBridge>, model_path: &Path, threads: i32) -> Result<Self, String> {
        if !model_path.is_file() {
            return Err(format!("ONNX model not found: {}", model_path.display()));
        }
        let wide = to_wide_null(model_path);
        let mut handle: u64 = 0;
        let rc = unsafe { (bridge.fn_ort_create)(wide.as_ptr(), threads, &mut handle) };
        if rc != 0 || handle == 0 {
            return Err(format!(
                "OrtBridgeCreateSession failed ({rc}): {}",
                bridge.ort_last_error()
            ));
        }
        Ok(Self { bridge, handle })
    }

    pub fn run_f32(&self, input: &[f32], shape: &[i64], max_out: usize) -> Result<Vec<f32>, String> {
        let mut out = vec![0.0f32; max_out];
        let mut actual: i64 = 0;
        let rc = unsafe {
            (self.bridge.fn_ort_run)(
                self.handle,
                input.as_ptr(),
                input.len() as i64,
                shape.as_ptr(),
                shape.len() as i32,
                out.as_mut_ptr(),
                max_out as i64,
                &mut actual,
            )
        };
        if rc != 0 {
            return Err(format!(
                "OrtBridgeRunFloat32 failed ({rc}): {}",
                self.bridge.ort_last_error()
            ));
        }
        out.truncate(actual.max(0) as usize);
        Ok(out)
    }
}

impl Drop for OrtCpuSession {
    fn drop(&mut self) {
        if self.handle != 0 {
            unsafe {
                (self.bridge.fn_ort_destroy)(self.handle);
            }
            self.handle = 0;
        }
    }
}

pub fn l2_normalize(vec: &mut [f32]) {
    let norm = vec.iter().map(|v| v * v).sum::<f32>().sqrt();
    if norm > 1e-9 && norm.is_finite() {
        for v in vec.iter_mut() {
            *v /= norm;
        }
    } else if !vec.is_empty() {
        vec.fill(0.0);
        vec[0] = 1.0;
    }
}

pub fn cosine_similarity(a: &[f32], b: &[f32]) -> f32 {
    if a.is_empty() || a.len() != b.len() {
        return -1.0;
    }
    let mut dot = 0.0f32;
    let mut na = 0.0f32;
    let mut nb = 0.0f32;
    for (&x, &y) in a.iter().zip(b.iter()) {
        dot += x * y;
        na += x * x;
        nb += y * y;
    }
    let denom = (na * nb).sqrt();
    if denom <= 1e-9 {
        -1.0
    } else {
        (dot / denom).clamp(-1.0, 1.0)
    }
}

/// In-place iterative Radix-2 Cooley-Tukey FFT for 512-point STFT frames.
fn fft_radix2_512(re: &mut [f32; 512], im: &mut [f32; 512]) {
    let n = 512usize;
    let mut j = 0usize;
    for i in 1..n {
        let mut bit = n >> 1;
        while (j & bit) != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }

    let mut len = 2usize;
    while len <= n {
        let ang = -2.0 * PI / (len as f32);
        let wlen_re = ang.cos();
        let wlen_im = ang.sin();
        for i in (0..n).step_by(len) {
            let mut w_re = 1.0f32;
            let mut w_im = 0.0f32;
            for k in 0..(len / 2) {
                let u_re = re[i + k];
                let u_im = im[i + k];
                let v_re = re[i + k + len / 2] * w_re - im[i + k + len / 2] * w_im;
                let v_im = re[i + k + len / 2] * w_im + im[i + k + len / 2] * w_re;
                re[i + k] = u_re + v_re;
                im[i + k] = u_im + v_im;
                re[i + k + len / 2] = u_re - v_re;
                im[i + k + len / 2] = u_im - v_im;
                let next_w_re = w_re * wlen_re - w_im * wlen_im;
                w_im = w_re * wlen_im + w_im * wlen_re;
                w_re = next_w_re;
            }
        }
        len <<= 1;
    }
}

fn build_mel_filterbank_80(sample_rate: usize) -> Vec<[f32; 257]> {
    // Continuous-Mel Kaldi triangular filterbank (1127 * ln(1 + hz/700), 20 Hz floor)
    let hz_to_mel = |hz: f32| 1127.0 * (1.0 + hz / 700.0).ln();

    let n_mels = 80usize;
    let n_fft = 512usize;
    let mel_min = hz_to_mel(20.0);
    let mel_max = hz_to_mel((sample_rate as f32) * 0.5);

    let mut mel_pts = vec![0.0f32; n_mels + 2];
    for (idx, pt) in mel_pts.iter_mut().enumerate() {
        let frac = (idx as f32) / ((n_mels + 1) as f32);
        *pt = mel_min + frac * (mel_max - mel_min);
    }

    let mut fb = vec![[0.0f32; 257]; n_mels];
    for m in 0..n_mels {
        let left = mel_pts[m];
        let center = mel_pts[m + 1];
        let right = mel_pts[m + 2];
        let up_den = (center - left).max(1e-6);
        let down_den = (right - center).max(1e-6);
        for (k, slot) in fb[m].iter_mut().enumerate() {
            let freq = (k as f32) * (sample_rate as f32) / (n_fft as f32);
            let mel = hz_to_mel(freq);
            let up = (mel - left) / up_den;
            let down = (right - mel) / down_den;
            *slot = up.min(down).max(0.0);
        }
    }
    fb
}

pub struct NativeBiometricEngine {
    pub ort_version: String,
    face_session: Option<OrtCpuSession>,
    voice_session: Option<OrtCpuSession>,
    mel_fb_16k: Vec<[f32; 257]>,
}

impl NativeBiometricEngine {
    pub fn initialize(bridge: Arc<MediaOrtBridge>, repo_root: &Path) -> Result<Self, String> {
        let ort_dll = repo_root
            .join("bin")
            .join("piper")
            .join("piper")
            .join("onnxruntime.dll");
        let ort_version = bridge.init_ort(&ort_dll)?;

        let face_onnx = repo_root
            .join("static")
            .join("biometrics")
            .join("w600k_mbf.onnx");
        let voice_onnx = repo_root
            .join("static")
            .join("biometrics")
            .join("voxceleb_resnet34_LM.onnx");

        let face_session = if face_onnx.is_file() {
            Some(OrtCpuSession::load(Arc::clone(&bridge), &face_onnx, 2)?)
        } else {
            None
        };
        let voice_session = if voice_onnx.is_file() {
            Some(OrtCpuSession::load(Arc::clone(&bridge), &voice_onnx, 2)?)
        } else {
            None
        };

        Ok(Self {
            ort_version,
            face_session,
            voice_session,
            mel_fb_16k: build_mel_filterbank_80(16_000),
        })
    }

    pub fn has_face_onnx(&self) -> bool {
        self.face_session.is_some()
    }

    pub fn has_voice_onnx(&self) -> bool {
        self.voice_session.is_some()
    }

    /// Tightly crop `bbox` (`CORR-02` zero background bleed) -> 112x112 NCHW RGB -> 512-D L2 ArcFace.
    pub fn encode_face_bgra_512d(
        &self,
        bgra: &[u8],
        width: u32,
        height: u32,
        bbox: Option<[i32; 4]>,
    ) -> Result<[f32; 512], String> {
        self.encode_face_bgra_512d_aligned(bgra, width, height, bbox, None)
    }

    /// Encode 512-D ArcFace embedding with optional 5-point Umeyama similarity alignment (`NOV-04`).
    pub fn encode_face_bgra_512d_aligned(
        &self,
        bgra: &[u8],
        width: u32,
        height: u32,
        bbox: Option<[i32; 4]>,
        landmarks_5pt: Option<[[f32; 2]; 5]>,
    ) -> Result<[f32; 512], String> {
        let session = self
            .face_session
            .as_ref()
            .ok_or_else(|| "w600k_mbf.onnx session unavailable".to_string())?;
        if width < 16 || height < 16 || bgra.len() < (width as usize) * (height as usize) * 4 {
            return Err("Invalid BGRA image dimensions".to_string());
        }

        const DST: usize = 112;
        let mut nchw = vec![0.0f32; 3 * DST * DST];
        let stride_w = width as usize;

        if let Some(lmk) = landmarks_5pt {
            let m = estimate_umeyama_similarity_2d(lmk)?;
            let a = m[0];
            let b = m[3];
            let tx = m[2];
            let ty = m[5];
            let inv_det = 1.0 / (a * a + b * b);
            let max_x = (width - 1) as i32;
            let max_y = (height - 1) as i32;

            for dy in 0..DST {
                let uy = (dy as f32) - ty;
                for dx in 0..DST {
                    let ux = (dx as f32) - tx;
                    let sx = ((a * ux + b * uy) * inv_det).clamp(0.0, max_x as f32);
                    let sy = ((-b * ux + a * uy) * inv_det).clamp(0.0, max_y as f32);

                    let ix0 = (sx.floor() as i32).clamp(0, max_x) as usize;
                    let ix1 = ((ix0 as i32) + 1).clamp(0, max_x) as usize;
                    let iy0 = (sy.floor() as i32).clamp(0, max_y) as usize;
                    let iy1 = ((iy0 as i32) + 1).clamp(0, max_y) as usize;
                    let fx = sx - (ix0 as f32);
                    let fy = sy - (iy0 as f32);

                    let i00 = (iy0 * stride_w + ix0) * 4;
                    let i10 = (iy0 * stride_w + ix1) * 4;
                    let i01 = (iy1 * stride_w + ix0) * 4;
                    let i11 = (iy1 * stride_w + ix1) * 4;

                    let w00 = (1.0 - fx) * (1.0 - fy);
                    let w10 = fx * (1.0 - fy);
                    let w01 = (1.0 - fx) * fy;
                    let w11 = fx * fy;

                    let bv = bgra[i00] as f32 * w00
                        + bgra[i10] as f32 * w10
                        + bgra[i01] as f32 * w01
                        + bgra[i11] as f32 * w11;
                    let gv = bgra[i00 + 1] as f32 * w00
                        + bgra[i10 + 1] as f32 * w10
                        + bgra[i01 + 1] as f32 * w01
                        + bgra[i11 + 1] as f32 * w11;
                    let rv = bgra[i00 + 2] as f32 * w00
                        + bgra[i10 + 2] as f32 * w10
                        + bgra[i01 + 2] as f32 * w01
                        + bgra[i11 + 2] as f32 * w11;

                    let spatial = dy * DST + dx;
                    nchw[spatial] = (rv - 127.5) / 128.0;
                    nchw[DST * DST + spatial] = (gv - 127.5) / 128.0;
                    nchw[2 * DST * DST + spatial] = (bv - 127.5) / 128.0;
                }
            }
        } else {
            let (x0, y0, cw, ch) = if let Some([bx, by, bw, bh]) = bbox {
                let x1 = bx.clamp(0, (width as i32) - 1);
                let y1 = by.clamp(0, (height as i32) - 1);
                let x2 = (bx + bw).clamp(x1 + 1, width as i32);
                let y2 = (by + bh).clamp(y1 + 1, height as i32);
                if (x2 - x1) >= 24 && (y2 - y1) >= 24 {
                    (x1 as u32, y1 as u32, (x2 - x1) as u32, (y2 - y1) as u32)
                } else {
                    (0, 0, width, height)
                }
            } else {
                (0, 0, width, height)
            };

            let max_x = (x0 + cw - 1) as i32;
            let max_y = (y0 + ch - 1) as i32;
            let min_x = x0 as i32;
            let min_y = y0 as i32;

            for dy in 0..DST {
                let sy = ((y0 as f32) + ((dy as f32 + 0.5) / (DST as f32)) * (ch as f32) - 0.5)
                    .clamp(min_y as f32, max_y as f32);
                let iy0 = (sy.floor() as i32).clamp(min_y, max_y) as usize;
                let iy1 = ((iy0 as i32) + 1).clamp(min_y, max_y) as usize;
                let fy = sy - (iy0 as f32);

                for dx in 0..DST {
                    let sx = ((x0 as f32) + ((dx as f32 + 0.5) / (DST as f32)) * (cw as f32) - 0.5)
                        .clamp(min_x as f32, max_x as f32);
                    let ix0 = (sx.floor() as i32).clamp(min_x, max_x) as usize;
                    let ix1 = ((ix0 as i32) + 1).clamp(min_x, max_x) as usize;
                    let fx = sx - (ix0 as f32);

                    let i00 = (iy0 * stride_w + ix0) * 4;
                    let i10 = (iy0 * stride_w + ix1) * 4;
                    let i01 = (iy1 * stride_w + ix0) * 4;
                    let i11 = (iy1 * stride_w + ix1) * 4;

                    let w00 = (1.0 - fx) * (1.0 - fy);
                    let w10 = fx * (1.0 - fy);
                    let w01 = (1.0 - fx) * fy;
                    let w11 = fx * fy;

                    let b = bgra[i00] as f32 * w00
                        + bgra[i10] as f32 * w10
                        + bgra[i01] as f32 * w01
                        + bgra[i11] as f32 * w11;
                    let g = bgra[i00 + 1] as f32 * w00
                        + bgra[i10 + 1] as f32 * w10
                        + bgra[i01 + 1] as f32 * w01
                        + bgra[i11 + 1] as f32 * w11;
                    let r = bgra[i00 + 2] as f32 * w00
                        + bgra[i10 + 2] as f32 * w10
                        + bgra[i01 + 2] as f32 * w01
                        + bgra[i11 + 2] as f32 * w11;

                    let spatial = dy * DST + dx;
                    nchw[spatial] = (r - 127.5) / 128.0;
                    nchw[DST * DST + spatial] = (g - 127.5) / 128.0;
                    nchw[2 * DST * DST + spatial] = (b - 127.5) / 128.0;
                }
            }
        }

        let raw = session.run_f32(&nchw, &[1, 3, 112, 112], 512)?;
        if raw.len() != 512 {
            return Err(format!("Expected 512-D ArcFace vector, got {}", raw.len()));
        }
        let mut out = [0.0f32; 512];
        out.copy_from_slice(&raw);
        l2_normalize(&mut out);
        Ok(out)
    }

    /// Extract 16 kHz 80-Mel log-fbank `[1, T, 80]` -> WeSpeaker ResNet34 256-D L2 voiceprint.
    pub fn encode_voice_pcm16_256d(&self, pcm16_16khz: &[i16]) -> Result<[f32; 256], String> {
        let session = self
            .voice_session
            .as_ref()
            .ok_or_else(|| "voxceleb_resnet34_LM.onnx session unavailable".to_string())?;
        if pcm16_16khz.len() < 400 {
            return Err("Audio clip too short (<25 ms @ 16 kHz)".to_string());
        }

        // Kaldi int16-scale signal with per-frame DC removal, 0.97 pre-emphasis, and Povey window
        let raw_samples: Vec<f32> = pcm16_16khz.iter().map(|&s| s as f32).collect();

        let win = 400usize;
        let hop = 160usize;
        let num_frames = 1 + (raw_samples.len() - win) / hop;
        let mut fbank = vec![0.0f32; num_frames * 80];

        let mut window = [0.0f32; 400];
        for (i, w) in window.iter_mut().enumerate() {
            let hann = 0.5 - 0.5 * (2.0 * PI * (i as f32) / ((win - 1) as f32)).cos();
            *w = hann.max(0.0).powf(0.85);
        }

        for frame_idx in 0..num_frames {
            let start = frame_idx * hop;
            let frame_slice = &raw_samples[start..start + win];
            let frame_mean = frame_slice.iter().sum::<f32>() / (win as f32);

            let mut re = [0.0f32; 512];
            let mut im = [0.0f32; 512];
            let mut prev = frame_slice[0] - frame_mean;
            re[0] = prev * 0.03 * window[0];
            for i in 1..win {
                let cur = frame_slice[i] - frame_mean;
                re[i] = (cur - 0.97 * prev) * window[i];
                prev = cur;
            }
            fft_radix2_512(&mut re, &mut im);

            let mut power = [0.0f32; 257];
            for k in 0..=256 {
                power[k] = re[k] * re[k] + im[k] * im[k];
            }

            for m in 0..80 {
                let mut energy = 0.0f32;
                for k in 0..257 {
                    energy += power[k] * self.mel_fb_16k[m][k];
                }
                fbank[frame_idx * 80 + m] = energy.max(1.192_092_9e-7).ln();
            }
        }

        // Cepstral Mean Normalization per Mel bin across time T
        for m in 0..80 {
            let mut sum = 0.0f32;
            for t in 0..num_frames {
                sum += fbank[t * 80 + m];
            }
            let mean = sum / (num_frames as f32);
            for t in 0..num_frames {
                fbank[t * 80 + m] -= mean;
            }
        }

        let raw = session.run_f32(&fbank, &[1, num_frames as i64, 80], 256)?;
        if raw.len() != 256 {
            return Err(format!("Expected 256-D WeSpeaker vector, got {}", raw.len()));
        }
        let mut out = [0.0f32; 256];
        out.copy_from_slice(&raw);
        l2_normalize(&mut out);
        Ok(out)
    }
}

// ============================================================================
// UNIFIED SENSOR BUS (Kinect v1 RGB-D + Any Standard UVC RGB Camera + Standby)
// ============================================================================

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SensorSelection {
    StandbySimulated,
    KinectV1(i32),
    UvcRgbCamera { index: i32, name: String },
}

pub struct UnifiedSensorBus {
    kinect_bridge: Option<KinectBridgeV3>,
    media_bridge: Option<Arc<MediaOrtBridge>>,
    sim: SimulatedSensorProvider,
    active: SensorSelection,
    pub kinect_count: i32,
    pub uvc_cameras: Vec<(i32, String)>,
    pub wasapi_mics: Vec<(i32, String)>,
    uvc_frame_buf: Vec<u8>,
    pub latest_rgb_frame: Option<(u32, u32, Vec<u8>)>,
    pub latest_face_bbox: Option<[i32; 4]>,
}

impl UnifiedSensorBus {
    /// Passively discover Kinect v1, UVC webcams, and WASAPI mics WITHOUT opening any streams.
    pub fn discover_passive(repo_root: &Path) -> Self {
        let kinect_dll = repo_root.join("bin").join("kinect_bridge_enhanced.dll");
        let media_dll = repo_root.join("bin").join("ic_media_ort_bridge.dll");

        let kinect_bridge = KinectBridgeV3::load(&kinect_dll).ok();
        let kinect_count = kinect_bridge
            .as_ref()
            .and_then(|b| b.sensor_count().ok())
            .unwrap_or(0);

        let media_bridge = MediaOrtBridge::load(&media_dll).ok();
        let uvc_cameras = media_bridge
            .as_ref()
            .map(|m| m.enumerate_uvc_cameras())
            .unwrap_or_default();
        let wasapi_mics = media_bridge
            .as_ref()
            .map(|m| m.enumerate_wasapi_mics())
            .unwrap_or_default();

        Self {
            kinect_bridge,
            media_bridge,
            sim: SimulatedSensorProvider::default(),
            active: SensorSelection::StandbySimulated,
            kinect_count,
            uvc_cameras,
            wasapi_mics,
            uvc_frame_buf: vec![0u8; 1280 * 720 * 4],
            latest_rgb_frame: None,
            latest_face_bbox: None,
        }
    }

    pub fn media_bridge(&self) -> Option<Arc<MediaOrtBridge>> {
        self.media_bridge.as_ref().map(Arc::clone)
    }

    /// Read 16 kHz mono PCM16 from Kinect v1 4-mic Hardware-AEC array when open, else WASAPI mic.
    pub fn read_duplex_mic_pcm16(&self, out_pcm: &mut [i16]) -> (usize, f32, bool) {
        if matches!(self.active, SensorSelection::KinectV1(_)) {
            if let Some(kb) = &self.kinect_bridge {
                if kb.is_open() {
                    if let Ok((n, _beam, _doa, _conf)) = kb.read_audio_pcm16(out_pcm) {
                        if n > 0 {
                            let sum_sq: f32 = out_pcm[..n]
                                .iter()
                                .map(|&s| {
                                    let v = (s as f32) / 32768.0;
                                    v * v
                                })
                                .sum();
                            let rms = (sum_sq / (n as f32)).sqrt();
                            return (n, rms, true);
                        }
                    }
                }
            }
        }
        if let Some(mb) = &self.media_bridge {
            if let Ok((n, rms)) = mb.wasapi_mic_read_pcm16(out_pcm) {
                return (n, rms, false);
            }
        }
        (0, 0.0, false)
    }

    pub fn active_selection(&self) -> &SensorSelection {
        &self.active
    }

    pub fn stop_to_standby(&mut self) {
        if let Some(kb) = &self.kinect_bridge {
            if kb.is_open() {
                kb.close_sensor();
            }
        }
        if let Some(mb) = &self.media_bridge {
            if mb.is_uvc_open() {
                mb.close_uvc_camera();
            }
        }
        self.active = SensorSelection::StandbySimulated;
    }

    pub fn activate(&mut self, selection: SensorSelection) -> Result<(), String> {
        self.stop_to_standby();
        match &selection {
            SensorSelection::StandbySimulated => {
                self.active = SensorSelection::StandbySimulated;
                Ok(())
            }
            SensorSelection::KinectV1(idx) => {
                let kb = self
                    .kinect_bridge
                    .as_ref()
                    .ok_or_else(|| "kinect_bridge_enhanced.dll unavailable".to_string())?;
                kb.open_sensor(*idx, true)
                    .map_err(|rc| format!("Kinect open failed (0x{:08X})", rc as u32))?;
                self.active = selection;
                Ok(())
            }
            SensorSelection::UvcRgbCamera { index, .. } => {
                let mb = self
                    .media_bridge
                    .as_ref()
                    .ok_or_else(|| "ic_media_ort_bridge.dll unavailable".to_string())?;
                mb.open_uvc_camera(*index, 640, 480)
                    .map_err(|rc| format!("UVC camera open failed (0x{:08X})", rc as u32))?;
                self.active = selection;
                Ok(())
            }
        }
    }

    pub fn poll_frame(&mut self) -> CanonicalSensorFrame {
        match &self.active {
            SensorSelection::KinectV1(_) => {
                if let Some(kb) = &self.kinect_bridge {
                    if let Ok(raw) = kb.poll_frame() {
                        if (raw.frame_flags & impression_kinect_ffi::KB_FRAME_HAS_COLOR) != 0 {
                            if let Ok((w, h)) = kb.copy_color_bgra(&mut self.uvc_frame_buf) {
                                let byte_len = (w as usize) * (h as usize) * 4;
                                if byte_len <= self.uvc_frame_buf.len() {
                                    let slice = &self.uvc_frame_buf[..byte_len];
                                    self.latest_rgb_frame = Some((w, h, slice.to_vec()));
                                    if let Some(ref mb) = self.media_bridge {
                                        if let Ok(analysis) = mb.analyze_bgra(slice, w, h) {
                                            self.latest_face_bbox = if analysis.face_detected != 0 {
                                                Some(analysis.face_bbox)
                                            } else {
                                                None
                                            };
                                        }
                                    }
                                }
                            }
                        }
                        return CanonicalSensorFrame::from_kinect_v3(&raw);
                    }
                }
                self.sim.poll_canonical_frame().unwrap()
            }
            SensorSelection::UvcRgbCamera { .. } => {
                if let Some(mb) = &self.media_bridge {
                    if let Ok(Some((w, h, ts))) = mb.poll_uvc_bgra(&mut self.uvc_frame_buf) {
                        let byte_len = (w as usize) * (h as usize) * 4;
                        let slice = &self.uvc_frame_buf[..byte_len];
                        self.latest_rgb_frame = Some((w, h, slice.to_vec()));
                        if let Ok(analysis) = mb.analyze_bgra(slice, w, h) {
                            let bs = ArkIt52Weights {
                                weights: analysis.arkit_52,
                            };
                            self.latest_face_bbox = if analysis.face_detected != 0 {
                                Some(analysis.face_bbox)
                            } else {
                                None
                            };
                            return CanonicalSensorFrame {
                                source: "uvc_rgb_camera",
                                timestamp_us: ts,
                                head_pitch_deg: analysis.head_pose[0],
                                head_yaw_deg: analysis.head_pose[1],
                                head_roll_deg: analysis.head_pose[2],
                                head_translation_m: [
                                    analysis.head_pose[3],
                                    analysis.head_pose[4],
                                    analysis.head_pose[5],
                                ],
                                blendshapes: bs,
                                face_tracked: analysis.face_detected != 0,
                                skeleton_tracked: false,
                                depth_liveness_rms_mm: 0.0,
                                audio_doa_deg: None,
                                audio_confidence: analysis.texture_liveness,
                                audio_aec_mode: 0,
                            };
                        }
                    }
                }
                self.sim.poll_canonical_frame().unwrap()
            }
            SensorSelection::StandbySimulated => self.sim.poll_canonical_frame().unwrap(),
        }
    }
}

impl Drop for UnifiedSensorBus {
    fn drop(&mut self) {
        self.stop_to_standby();
    }
}

pub fn default_repo_root() -> PathBuf {
    PathBuf::from(r"d:\Projects\impressioncore")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dpapi_round_trip_seals_and_unseals_secret() {
        let secret = b"sovereign-ed25519-key-material-32b";
        let sealed = dpapi_protect(secret).expect("DPAPI protect");
        assert_ne!(sealed, secret);
        let plain = dpapi_unprotect(&sealed).expect("DPAPI unprotect");
        assert_eq!(plain, secret);
    }

    #[test]
    fn umeyama_similarity_recovers_exact_2d_rotation_scale_and_translation() {
        let theta = 22.5f32.to_radians();
        let scale = 1.65f32;
        let tx = 48.0f32;
        let ty = 31.0f32;
        let (s, c) = theta.sin_cos();
        let mut src = [[0.0f32; 2]; 5];
        for i in 0..5 {
            let [rx, ry] = ARCFACE_REF_5PTS[i];
            src[i] = [scale * (c * rx - s * ry) + tx, scale * (s * rx + c * ry) + ty];
        }
        let m = estimate_umeyama_similarity_2d(src).expect("umeyama solve");
        for i in 0..5 {
            let [px, py] = src[i];
            let mx = m[0] * px + m[1] * py + m[2];
            let my = m[3] * px + m[4] * py + m[5];
            let err = ((mx - ARCFACE_REF_5PTS[i][0]).powi(2)
                + (my - ARCFACE_REF_5PTS[i][1]).powi(2))
            .sqrt();
            assert!(err < 1e-4, "Umeyama landmark {i} error too large: {err}");
        }
    }

    #[test]
    fn live_onnx_biometrics_and_uvc_rgb_blendshape_analyzer_work() {
        let root = default_repo_root();
        let dll = root.join("bin").join("ic_media_ort_bridge.dll");
        if !dll.is_file() {
            return;
        }
        let bridge = MediaOrtBridge::load(&dll).expect("load ic_media_ort_bridge.dll");

        // 1. Synthetic 320x240 skin-toned face BGRA frame -> UVC analyzer
        let w = 320u32;
        let h = 240u32;
        let mut bgra = vec![25u8; (w * h * 4) as usize];
        for y in 60..185 {
            for x in 105..215 {
                let idx = ((y * w + x) * 4) as usize;
                let noise = (((x * 17 + y * 31) % 23) as u8).saturating_sub(11);
                bgra[idx] = 112u8.saturating_add(noise);     // B
                bgra[idx + 1] = 142u8.saturating_add(noise); // G
                bgra[idx + 2] = 196u8.saturating_add(noise); // R (skin Cr/Cb)
                bgra[idx + 3] = 255;
            }
        }
        let analysis = bridge.analyze_bgra(&bgra, w, h).expect("analyze_bgra");
        assert_eq!(analysis.face_detected, 1);
        assert!(analysis.confidence > 0.7);

        // 2. Native 512-D ArcFace + 256-D WeSpeaker ONNX inference on CPU (0 MiB VRAM)
        let bio = NativeBiometricEngine::initialize(Arc::clone(&bridge), &root)
            .expect("init NativeBiometricEngine");
        assert!(bio.has_face_onnx());
        assert!(bio.has_voice_onnx());

        let emb_a = bio
            .encode_face_bgra_512d(&bgra, w, h, Some(analysis.face_bbox))
            .expect("encode 512d face");
        assert!((cosine_similarity(&emb_a, &emb_a) - 1.0).abs() < 1e-4);

        let pcm_a: Vec<i16> = (0..16_000)
            .map(|i| {
                let t = (i as f32) / 16_000.0;
                (((2.0 * PI * 165.0 * t).sin() * 0.6 + (2.0 * PI * 330.0 * t).sin() * 0.3)
                    * 16_000.0) as i16
            })
            .collect();
        let pcm_b: Vec<i16> = (0..16_000)
            .map(|i| {
                let t = (i as f32) / 16_000.0;
                (((2.0 * PI * 740.0 * t).sin() * 0.6 + (2.0 * PI * 1480.0 * t).sin() * 0.3)
                    * 16_000.0) as i16
            })
            .collect();
        let vp_a = bio.encode_voice_pcm16_256d(&pcm_a).expect("voiceprint A");
        let vp_b = bio.encode_voice_pcm16_256d(&pcm_b).expect("voiceprint B");
        assert!((cosine_similarity(&vp_a, &vp_a) - 1.0).abs() < 1e-4);
        assert!(cosine_similarity(&vp_a, &vp_b) < 0.92);
    }
}
