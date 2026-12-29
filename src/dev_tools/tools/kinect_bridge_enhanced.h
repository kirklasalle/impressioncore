/**
 * ImpressionCore Kinect Bridge Enhanced v3.0 — C ABI Header
 * =========================================================
 * Zero-copy C FFI contract shared between C++20 `kinect_bridge_enhanced.dll`
 * and the standalone Rust `impression-avatar` native engine (plus legacy Python ctypes).
 */

#pragma once

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#ifdef KINECT_BRIDGE_EXPORTS
#define KB_API __declspec(dllexport)
#else
#define KB_API __declspec(dllimport)
#endif

enum KinectFrameFlags : uint32_t {
    KB_FRAME_HAS_COLOR    = 1u << 0,
    KB_FRAME_HAS_DEPTH    = 1u << 1,
    KB_FRAME_HAS_SKELETON = 1u << 2,
    KB_FRAME_HAS_FACE     = 1u << 3,
    KB_FRAME_HAS_AUDIO    = 1u << 4,
};

struct KinectNativeFrameV3 {
    uint32_t struct_size;           // Must equal 1936 (sizeof(KinectNativeFrameV3))
    uint32_t frame_flags;           // Bitmask of KinectFrameFlags
    uint64_t timestamp_us;          // Monotonic QPC timestamp in microseconds
    uint32_t color_width;           // Active color width (640 or 320)
    uint32_t color_height;          // Active color height (480 or 240)
    uint32_t depth_width;           // Active depth width (320)
    uint32_t depth_height;          // Active depth height (240)
    float head_pose[7];             // [scale, pitch_deg, yaw_deg, roll_deg, tx_m, ty_m, tz_m]
    float animation_units[6];       // Candide-3 AU0..AU5 in [-1.0, +1.0]
    float shape_units[11];          // Candide-3 SU0..SU10
    int32_t su_converged;           // 1 if Candide-3 shape units converged, else 0
    int32_t face_vertex_count;      // 0..121
    float face_vertices[121 * 3];   // 121 * [x, y, z] in meters
    int32_t skeleton_tracked;       // 1 if tracked skeleton present, else 0
    int32_t skeleton_index;         // Tracked skeleton slot [0..5] or -1
    float skeleton_joints[20 * 3];  // 20 * [x, y, z] in meters (smoothed)
    int32_t skeleton_states[20];    // 0=not_tracked, 1=inferred, 2=tracked
    float depth_liveness_rms_mm;    // 3D depth plane-residual RMS relief in mm
    float audio_beam_deg;           // Active 4-mic hardware beam azimuth [-50..+50]
    float audio_doa_deg;            // Sound source localization azimuth [-50..+50]
    float audio_confidence;         // Sound source confidence [0.0..1.0]
    uint32_t audio_aec_mode;        // 0=inactive, 2=optibeam_only, 4=optibeam_and_aec
};

#ifdef __cplusplus
static_assert(sizeof(KinectNativeFrameV3) == 1936, "KinectNativeFrameV3 ABI size mismatch");
#endif

// v3.0 Standalone Native Sensor Lifecycle & Zero-Copy Polling (Pure INuiSensor COM)
KB_API int NativeSensorGetCount(int32_t* outCount);
KB_API int NativeSensorOpen(int32_t sensorIndex, int32_t preferHardwareAec, const wchar_t* pszModelDir);
KB_API void NativeSensorClose(void);
KB_API int NativeSensorIsOpen(void);
KB_API int NativeSensorPollFrame(KinectNativeFrameV3* outFrame);
KB_API int NativeSensorCopyColorBGRA(uint8_t* outBgra, int32_t maxBytes, int32_t* outWidth, int32_t* outHeight);
KB_API int NativeSensorCopyDepthD13P3(uint16_t* outDepth, int32_t maxPixels, int32_t* outWidth, int32_t* outHeight);
KB_API int NativeSensorSetTilt(int32_t angleDeg);

// v3.0 Live 16 kHz Mono PCM16 Hardware-AEC + 4-Mic Beamformed Audio Stream
KB_API int InitAudioCaptureEx(void* pSensorPtr, int32_t preferHardwareAec);
KB_API int ReadAudioSamplesPCM16(
    int16_t* outSamples,
    int32_t maxSamples,
    double* outBeamDeg,
    double* outSourceDeg,
    double* outConfidence
);
KB_API int GetAudioSystemMode(void);

// v2.0 / Legacy Backward-Compatible Exports
KB_API int InitFaceTracking(int width, int height, const wchar_t* pszModelPath);
KB_API void ShutdownFaceTracking(void);
KB_API int ProcessFace(void* colorBuffer, void* depthBuffer, float* outPose);
KB_API int ProcessFaceEx(void* colorBuffer, int width, int height, int strideBytes, void* depthBuffer, float* outPose);
KB_API int GetFacePose(float* pitch, float* yaw, float* roll);
KB_API int GetFaceMesh(float* points, int maxPoints);
KB_API int GetFaceAnimationUnits(float* outAU, int maxAU);
KB_API int GetFaceShapeUnits(float* outSU, int maxSU, int* converged);
KB_API int LinkFaceToSkeleton(int skeletonIndex);
KB_API int GetLinkedSkeletonIndex(void);
KB_API int GetFullSkeleton(void* pSensorPtr, float* outJoints60, int* outStates20, int* outSkeletonIndex, int timeoutMs);
KB_API int InitAudioCapture(void* pSensorPtr);
KB_API void ShutdownAudioCapture(void);
KB_API int GetBeamAngle(double* beamAngle);
KB_API int SetBeamAngle(double angleDeg);
KB_API int GetSoundSourceAngle(double* sourceAngle, double* confidence);
KB_API int GetAccelerometer(void* pSensorPtr, float* x, float* y, float* z);
KB_API int GetColorSettings(void* pSensorPtr, double* brightness, double* contrast);
KB_API int SetColorSettings(void* pSensorPtr, double brightness, double contrast);
KB_API const char* GetBridgeVersion(void);
KB_API int GetFeatureFlags(void);

#ifdef __cplusplus
}
#endif
