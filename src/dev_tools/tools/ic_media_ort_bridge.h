/**
 * ImpressionCore Universal UVC RGB Camera & ONNX Runtime Bridge v1.0 — C ABI Header
 * =================================================================================
 * Pure Windows 10 MediaFoundation UVC webcam discovery/capture + dynamic ORT v14
 * CPU inference engine (`0 MiB` VRAM, zero Kinect SDK runtime dependency).
 */

#pragma once

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#ifdef IC_MEDIA_ORT_EXPORTS
#define ICMO_API __declspec(dllexport)
#else
#define ICMO_API __declspec(dllimport)
#endif

struct UvcRgbAnalysisV1 {
    uint32_t struct_size;       // Must equal 264 (sizeof(UvcRgbAnalysisV1))
    int32_t face_detected;      // 1 if face ROI tracked, else 0
    int32_t face_bbox[4];       // [x, y, w, h] in pixels
    float head_pose[6];         // [pitch_deg, yaw_deg, roll_deg, tx_m, ty_m, tz_m]
    float arkit_52[52];         // Canonical ARKit 52 blendshape weights in [0.0, 1.0]
    float texture_liveness;     // Passive Laplacian sharpness anti-spoofing score [0.0, 1.0]
    float confidence;           // Tracking confidence [0.0, 1.0]
};

#ifdef __cplusplus
static_assert(sizeof(UvcRgbAnalysisV1) == 264, "UvcRgbAnalysisV1 ABI size mismatch");
#endif

// 1. Passive & Active Universal UVC RGB Camera API (Windows Media Foundation)
ICMO_API int UvcGetCameraCount(int32_t* outCount);
ICMO_API int UvcGetCameraNameUtf8(int32_t cameraIndex, char* outNameUtf8, int32_t maxBytes);
ICMO_API int UvcOpenCamera(int32_t cameraIndex, int32_t preferredWidth, int32_t preferredHeight);
ICMO_API void UvcCloseCamera(void);
ICMO_API int UvcIsCameraOpen(void);
ICMO_API int UvcPollFrameBGRA(
    uint8_t* outBgra,
    int32_t maxBytes,
    int32_t* outWidth,
    int32_t* outHeight,
    uint64_t* outTimestampUs
);
ICMO_API int UvcAnalyzeFaceAndBlendshapesBGRA(
    const uint8_t* bgraBuffer,
    int32_t width,
    int32_t height,
    int32_t strideBytes,
    UvcRgbAnalysisV1* outAnalysis
);

// 2. Dynamic ONNX Runtime C-ABI v14 CPU Session Runner (0 MiB VRAM)
ICMO_API int OrtBridgeInit(const wchar_t* pszOrtDllPath);
ICMO_API const char* OrtBridgeGetVersion(void);
ICMO_API int OrtBridgeCreateSession(
    const wchar_t* pszModelPath,
    int32_t intraOpThreads,
    uint64_t* outSessionHandle
);
ICMO_API void OrtBridgeDestroySession(uint64_t sessionHandle);
ICMO_API int OrtBridgeRunFloat32(
    uint64_t sessionHandle,
    const float* inputData,
    int64_t inputElementCount,
    const int64_t* inputShape,
    int32_t inputRank,
    float* outputData,
    int64_t maxOutputElements,
    int64_t* outActualElements
);
ICMO_API const char* OrtBridgeGetLastError(void);

#ifdef __cplusplus
}
#endif
