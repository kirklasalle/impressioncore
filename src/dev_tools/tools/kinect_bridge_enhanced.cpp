/**
 * Enhanced Kinect Bridge v2.0 for ImpressionCore
 * ==============================================
 *
 * Repairs & extends the Kinect v1 bridge:
 * - Thread-safe std::mutex locking across COM FaceTracker & NuiAudioBeam calls
 * - Full Candide-3 121-vertex 3D face mesh driven by BOTH 11 Shape Units (SU)
 *   and 6 Animation Units (AU), while remaining 87-point backward-compatible
 * - Exports GetFaceAnimationUnits, GetFaceShapeUnits, GetFullSkeleton (20 joints),
 *   and live INuiAudioBeam GetBeamAngle / SetBeamAngle / GetSoundSourceAngle
 * - Configures Kinect Audio DMO AEC / mic-array property store when available
 *
 * Build Instructions:
 *   build_kinect_bridge.bat --no-pause
 *
 * Author: ImpressionCore Team
 * Updated: December 2026
 */

#include <windows.h>
#include <NuiApi.h>
#include <FaceTrackLib.h>
#include <stdint.h>
#include <stdio.h>
#include <math.h>
#include <mutex>

// Audio DMO interfaces
#include <mmdeviceapi.h>
#include <Audioclient.h>
#include <wmcodecdsp.h>
#include <uuids.h>
#include <mfapi.h>

#define EXPORT extern "C" __declspec(dllexport)

static const double KINECT_PI = 3.14159265358979323846;

// Avoid external wmcodecdspuuid.lib linkage pitfalls by declaring standard AEC DMO keys locally.
static const PROPERTYKEY IC_MFPKEY_WMAAECMA_SYSTEM_MODE = {
    { 0x6f52c567, 0x0360, 0x4bd2, { 0x96, 0x17, 0xcc, 0xbf, 0x14, 0x21, 0xc9, 0x39 } }, 2
};
static const PROPERTYKEY IC_MFPKEY_WMAAECMA_FEATR_MODE = {
    { 0x6f52c567, 0x0360, 0x4bd2, { 0x96, 0x17, 0xcc, 0xbf, 0x14, 0x21, 0xc9, 0x39 } }, 5
};
static const PROPERTYKEY IC_MFPKEY_WMAAECMA_MIC_ARRAY_MODE = {
    { 0x6f52c567, 0x0360, 0x4bd2, { 0x96, 0x17, 0xcc, 0xbf, 0x14, 0x21, 0xc9, 0x39 } }, 7
};
static const GUID IC_IID_IMediaObject = {
    0xd8ad0f58, 0x5494, 0x4102, { 0x97, 0xc5, 0xec, 0x79, 0x8e, 0x59, 0xbc, 0xf4 }
};
static const GUID IC_IID_IPropertyStore = {
    0x886d8eeb, 0x8cf2, 0x4446, { 0x8d, 0x02, 0xcd, 0xba, 0x1d, 0xbd, 0xcf, 0x99 }
};

// ============================================================================
// GLOBAL STATE & MUTEXES
// ============================================================================

static std::mutex g_FaceMutex;
static std::mutex g_AudioMutex;

// Face Tracking
static IFTFaceTracker* g_pFaceTracker = NULL;
static IFTResult* g_pFTResult = NULL;
static IFTImage* g_pVideoFrame = NULL;
static IFTImage* g_pDepthFrame = NULL;

// Audio
static INuiAudioBeam* g_pAudioBeam = NULL;
static IMediaObject* g_pAudioDMO = NULL;
static IPropertyStore* g_pAudioProps = NULL;
static bool g_AudioInitialized = false;
static double g_BeamAngle = 0.0;
static double g_SourceAngle = 0.0;
static double g_SourceConfidence = 0.0;

// Face-Skeleton linkage
static int g_LinkedSkeletonIndex = -1;

// ============================================================================
// FACE TRACKING
// ============================================================================

EXPORT int InitFaceTracking(int width, int height, const wchar_t* pszModelPath) {
    std::lock_guard<std::mutex> lock(g_FaceMutex);
    if (g_pFaceTracker) return 1; // Already initialized

    g_pFaceTracker = FTCreateFaceTracker();
    if (!g_pFaceTracker) return -1;

    FT_CAMERA_CONFIG videoConfig = { (UINT)width, (UINT)height, 0 };
    FT_CAMERA_CONFIG depthConfig = { 320, 240, 0 };

    printf("[KinectBridge] InitFaceTracking: %dx%d\n", width, height);

    HRESULT hr = g_pFaceTracker->Initialize(&videoConfig, &depthConfig, NULL, pszModelPath);
    if (FAILED(hr)) {
        g_pFaceTracker->Release();
        g_pFaceTracker = NULL;
        printf("[KinectBridge] FaceTracker Init FAILED: 0x%08X\n", hr);
        return (int)hr;
    }

    hr = g_pFaceTracker->CreateFTResult(&g_pFTResult);
    if (FAILED(hr)) {
        g_pFaceTracker->Release();
        g_pFaceTracker = NULL;
        return (int)hr;
    }

    g_pVideoFrame = FTCreateImage();
    g_pDepthFrame = FTCreateImage();

    printf("[KinectBridge] Face Tracking v2.0 initialized successfully\n");
    return 0;
}

EXPORT void ShutdownFaceTracking() {
    std::lock_guard<std::mutex> lock(g_FaceMutex);
    if (g_pFTResult) { g_pFTResult->Release(); g_pFTResult = NULL; }
    if (g_pFaceTracker) { g_pFaceTracker->Release(); g_pFaceTracker = NULL; }
    if (g_pVideoFrame) { g_pVideoFrame->Release(); g_pVideoFrame = NULL; }
    if (g_pDepthFrame) { g_pDepthFrame->Release(); g_pDepthFrame = NULL; }
    printf("[KinectBridge] Face Tracking shutdown\n");
}

EXPORT int ProcessFace(void* colorBuffer, void* depthBuffer, float* outPose) {
    std::lock_guard<std::mutex> lock(g_FaceMutex);
    if (!g_pFaceTracker || !g_pFTResult || !g_pVideoFrame) return -1;
    if (!colorBuffer || !outPose) return -2;

    g_pVideoFrame->Attach(640, 480, colorBuffer, FTIMAGEFORMAT_UINT8_B8G8R8X8, 640 * 4);

    if (depthBuffer && g_pDepthFrame) {
        g_pDepthFrame->Attach(320, 240, depthBuffer, FTIMAGEFORMAT_UINT16_D13P3, 320 * 2);
    }

    FT_SENSOR_DATA sensorData(g_pVideoFrame, (depthBuffer && g_pDepthFrame) ? g_pDepthFrame : NULL, 1.0f, NULL);

    HRESULT hr = g_pFaceTracker->ContinueTracking(&sensorData, NULL, g_pFTResult);
    if (FAILED(hr)) {
        hr = g_pFaceTracker->StartTracking(&sensorData, NULL, NULL, g_pFTResult);
    }

    if (SUCCEEDED(hr) && SUCCEEDED(g_pFTResult->GetStatus())) {
        float scale = 1.0f;
        float rotation[3] = { 0, 0, 0 };
        float translation[3] = { 0, 0, 0 };
        g_pFTResult->Get3DPose(&scale, rotation, translation);

        outPose[0] = scale;
        outPose[1] = rotation[0];
        outPose[2] = rotation[1];
        outPose[3] = rotation[2];
        outPose[4] = translation[0];
        outPose[5] = translation[1];
        outPose[6] = translation[2];
        return 0;
    }

    return (int)hr;
}

EXPORT int GetFacePose(float* pitch, float* yaw, float* roll) {
    std::lock_guard<std::mutex> lock(g_FaceMutex);
    if (!g_pFTResult || !pitch || !yaw || !roll) return -1;
    if (FAILED(g_pFTResult->GetStatus())) return -2;

    float scale = 1.0f;
    float rotation[3] = { 0, 0, 0 };
    float translation[3] = { 0, 0, 0 };
    g_pFTResult->Get3DPose(&scale, rotation, translation);

    *pitch = rotation[0];
    *yaw = rotation[1];
    *roll = rotation[2];
    return 0;
}

/**
 * Get Candide-3 3D face mesh (up to 121 vertices; compatible with 87-point callers).
 * Uses BOTH Shape Units (11 SUs) and Animation Units (6 AUs) + 3D Pose.
 */
EXPORT int GetFaceMesh(float* points, int maxPoints) {
    std::lock_guard<std::mutex> lock(g_FaceMutex);
    if (!points || maxPoints <= 0) return -1;
    if (!g_pFaceTracker || !g_pFTResult) return -1;
    if (FAILED(g_pFTResult->GetStatus())) return -2;

    FLOAT headScale = 1.0f;
    FLOAT* pSU = NULL;
    UINT numSU = 0;
    BOOL suConverged = FALSE;
    HRESULT hrSU = g_pFaceTracker->GetShapeUnits(&headScale, &pSU, &numSU, &suConverged);
    if (FAILED(hrSU)) {
        pSU = NULL;
        numSU = 0;
    }

    FLOAT* pAU = NULL;
    UINT numAU = 0;
    HRESULT hrAU = g_pFTResult->GetAUCoefficients(&pAU, &numAU);
    if (FAILED(hrAU)) {
        pAU = NULL;
        numAU = 0;
    }

    FLOAT poseScale = 1.0f;
    FLOAT rotation[3] = { 0, 0, 0 };
    FLOAT translation[3] = { 0, 0, 0 };
    if (FAILED(g_pFTResult->Get3DPose(&poseScale, rotation, translation))) {
        poseScale = 1.0f;
    }

    IFTModel* pModel = NULL;
    HRESULT hr = g_pFaceTracker->GetFaceModel(&pModel);
    if (FAILED(hr) || !pModel) return -3;

    UINT modelVerts = pModel->GetVertexCount();
    UINT vertexCount = modelVerts;
    if (vertexCount > (UINT)maxPoints) vertexCount = (UINT)maxPoints;
    if (vertexCount == 0) {
        pModel->Release();
        return -4;
    }

    FT_VECTOR3D* pPts = new FT_VECTOR3D[modelVerts];
    hr = pModel->Get3DShape(
        pSU,
        numSU,
        pAU,
        numAU,
        poseScale,
        rotation,
        translation,
        pPts,
        modelVerts
    );

    if (SUCCEEDED(hr)) {
        for (UINT i = 0; i < vertexCount; i++) {
            points[i * 3 + 0] = pPts[i].x;
            points[i * 3 + 1] = pPts[i].y;
            points[i * 3 + 2] = pPts[i].z;
        }
    }

    delete[] pPts;
    pModel->Release();

    return SUCCEEDED(hr) ? (int)vertexCount : (int)hr;
}

EXPORT int GetFaceAnimationUnits(float* outAU, int maxAU) {
    std::lock_guard<std::mutex> lock(g_FaceMutex);
    if (!outAU || maxAU <= 0 || !g_pFTResult) return -1;
    if (FAILED(g_pFTResult->GetStatus())) return -2;

    FLOAT* pAU = NULL;
    UINT numAU = 0;
    HRESULT hr = g_pFTResult->GetAUCoefficients(&pAU, &numAU);
    if (FAILED(hr) || !pAU) return -3;

    UINT count = numAU < (UINT)maxAU ? numAU : (UINT)maxAU;
    for (UINT i = 0; i < count; i++) {
        outAU[i] = pAU[i];
    }
    return (int)count;
}

EXPORT int GetFaceShapeUnits(float* outSU, int maxSU, int* converged) {
    std::lock_guard<std::mutex> lock(g_FaceMutex);
    if (!outSU || maxSU <= 0 || !g_pFaceTracker || !g_pFTResult) return -1;
    if (FAILED(g_pFTResult->GetStatus())) return -2;

    FLOAT headScale = 1.0f;
    FLOAT* pSU = NULL;
    UINT numSU = 0;
    BOOL suConverged = FALSE;
    HRESULT hr = g_pFaceTracker->GetShapeUnits(&headScale, &pSU, &numSU, &suConverged);
    if (FAILED(hr) || !pSU) return -3;

    if (converged) *converged = suConverged ? 1 : 0;
    UINT count = numSU < (UINT)maxSU ? numSU : (UINT)maxSU;
    for (UINT i = 0; i < count; i++) {
        outSU[i] = pSU[i];
    }
    return (int)count;
}

EXPORT int LinkFaceToSkeleton(int skeletonIndex) {
    if (skeletonIndex < -1 || skeletonIndex >= NUI_SKELETON_COUNT) return -1;
    g_LinkedSkeletonIndex = skeletonIndex;
    return 0;
}

EXPORT int GetLinkedSkeletonIndex() {
    return g_LinkedSkeletonIndex;
}

// ============================================================================
// SKELETON TRACKING
// ============================================================================

struct SimpleSkeleton {
    float Head[3];
    float Neck[3];
    float HandLeft[3];
    float HandRight[3];
    int IsTracked;
    int SkeletonIndex;
};

EXPORT int GetSkeleton(void* pSensorPtr, SimpleSkeleton* outSkeleton, int timeoutMs) {
    if (!pSensorPtr || !outSkeleton) return -1;

    INuiSensor* pSensor = static_cast<INuiSensor*>(pSensorPtr);
    NUI_SKELETON_FRAME skeletonFrame = {0};
    HRESULT hr = pSensor->NuiSkeletonGetNextFrame(timeoutMs, &skeletonFrame);
    if (FAILED(hr)) return (int)hr;

    int startIdx = (g_LinkedSkeletonIndex >= 0) ? g_LinkedSkeletonIndex : 0;
    int endIdx = (g_LinkedSkeletonIndex >= 0) ? g_LinkedSkeletonIndex + 1 : NUI_SKELETON_COUNT;

    for (int i = startIdx; i < endIdx && i < NUI_SKELETON_COUNT; ++i) {
        if (skeletonFrame.SkeletonData[i].eTrackingState == NUI_SKELETON_TRACKED) {
            const NUI_SKELETON_DATA& data = skeletonFrame.SkeletonData[i];

            auto CopyVec = [&](const Vector4& src, float* dst) {
                dst[0] = src.x; dst[1] = src.y; dst[2] = src.z;
            };

            CopyVec(data.SkeletonPositions[NUI_SKELETON_POSITION_HEAD], outSkeleton->Head);
            CopyVec(data.SkeletonPositions[NUI_SKELETON_POSITION_SHOULDER_CENTER], outSkeleton->Neck);
            CopyVec(data.SkeletonPositions[NUI_SKELETON_POSITION_HAND_LEFT], outSkeleton->HandLeft);
            CopyVec(data.SkeletonPositions[NUI_SKELETON_POSITION_HAND_RIGHT], outSkeleton->HandRight);

            outSkeleton->IsTracked = 1;
            outSkeleton->SkeletonIndex = i;
            return 0;
        }
    }

    outSkeleton->IsTracked = 0;
    outSkeleton->SkeletonIndex = -1;
    return 0;
}

EXPORT int GetFullSkeleton(void* pSensorPtr, float* outJoints60, int* outStates20, int* outSkeletonIndex, int timeoutMs) {
    if (!pSensorPtr || !outJoints60 || !outStates20) return -1;

    INuiSensor* pSensor = static_cast<INuiSensor*>(pSensorPtr);
    NUI_SKELETON_FRAME skeletonFrame = {0};
    HRESULT hr = pSensor->NuiSkeletonGetNextFrame(timeoutMs, &skeletonFrame);
    if (FAILED(hr)) return (int)hr;

    int startIdx = (g_LinkedSkeletonIndex >= 0) ? g_LinkedSkeletonIndex : 0;
    int endIdx = (g_LinkedSkeletonIndex >= 0) ? g_LinkedSkeletonIndex + 1 : NUI_SKELETON_COUNT;

    for (int i = startIdx; i < endIdx && i < NUI_SKELETON_COUNT; ++i) {
        if (skeletonFrame.SkeletonData[i].eTrackingState == NUI_SKELETON_TRACKED) {
            const NUI_SKELETON_DATA& data = skeletonFrame.SkeletonData[i];
            for (int j = 0; j < NUI_SKELETON_POSITION_COUNT; ++j) {
                outJoints60[j * 3 + 0] = data.SkeletonPositions[j].x;
                outJoints60[j * 3 + 1] = data.SkeletonPositions[j].y;
                outJoints60[j * 3 + 2] = data.SkeletonPositions[j].z;
                outStates20[j] = (int)data.eSkeletonPositionTrackingState[j];
            }
            if (outSkeletonIndex) *outSkeletonIndex = i;
            return 1;
        }
    }

    if (outSkeletonIndex) *outSkeletonIndex = -1;
    return 0;
}

// ============================================================================
// AUDIO CAPTURE (LIVE 4-MIC INuiAudioBeam + DMO AEC)
// ============================================================================

EXPORT int InitAudioCapture(void* pSensorPtr) {
    std::lock_guard<std::mutex> lock(g_AudioMutex);
    if (g_AudioInitialized && g_pAudioBeam) return 1;
    if (!pSensorPtr) return -1;

    INuiSensor* pSensor = static_cast<INuiSensor*>(pSensorPtr);

    INuiAudioBeam* pAudioBeam = NULL;
    HRESULT hr = pSensor->NuiGetAudioSource(&pAudioBeam);
    if (FAILED(hr) || !pAudioBeam) {
        printf("[KinectBridge] NuiGetAudioSource FAILED: 0x%08X\n", hr);
        return (int)(FAILED(hr) ? hr : E_FAIL);
    }

    g_pAudioBeam = pAudioBeam;

    // Optionally retain DMO + configure hardware AEC + mic-array mode if available
    if (SUCCEEDED(g_pAudioBeam->QueryInterface(IC_IID_IMediaObject, (void**)&g_pAudioDMO)) && g_pAudioDMO) {
        if (SUCCEEDED(g_pAudioDMO->QueryInterface(IC_IID_IPropertyStore, (void**)&g_pAudioProps)) && g_pAudioProps) {
            PROPVARIANT pv;
            PropVariantInit(&pv);
            pv.vt = VT_I4;
            pv.lVal = 4; // OPTIBEAM_ARRAY_AND_AEC
            g_pAudioProps->SetValue(IC_MFPKEY_WMAAECMA_SYSTEM_MODE, pv);
            pv.vt = VT_BOOL;
            pv.boolVal = VARIANT_TRUE;
            g_pAudioProps->SetValue(IC_MFPKEY_WMAAECMA_FEATR_MODE, pv);
            pv.vt = VT_BOOL;
            pv.boolVal = VARIANT_TRUE;
            g_pAudioProps->SetValue(IC_MFPKEY_WMAAECMA_MIC_ARRAY_MODE, pv);
            PropVariantClear(&pv);
        }
    }

    g_AudioInitialized = true;
    printf("[KinectBridge] Live 4-mic INuiAudioBeam + DMO AEC initialized\n");
    return 0;
}

EXPORT void ShutdownAudioCapture() {
    std::lock_guard<std::mutex> lock(g_AudioMutex);
    if (g_pAudioProps) { g_pAudioProps->Release(); g_pAudioProps = NULL; }
    if (g_pAudioDMO) { g_pAudioDMO->Release(); g_pAudioDMO = NULL; }
    if (g_pAudioBeam) { g_pAudioBeam->Release(); g_pAudioBeam = NULL; }
    g_AudioInitialized = false;
    g_BeamAngle = 0.0;
    g_SourceAngle = 0.0;
    g_SourceConfidence = 0.0;
    printf("[KinectBridge] Audio capture shutdown\n");
}

EXPORT int GetBeamAngle(double* beamAngle) {
    std::lock_guard<std::mutex> lock(g_AudioMutex);
    if (!beamAngle) return -1;
    if (!g_AudioInitialized || !g_pAudioBeam) return -2;

    double angleRad = 0.0;
    HRESULT hr = g_pAudioBeam->GetBeam(&angleRad);
    if (SUCCEEDED(hr)) {
        g_BeamAngle = angleRad * (180.0 / KINECT_PI);
        *beamAngle = g_BeamAngle;
        return 0;
    }
    return (int)hr;
}

EXPORT int SetBeamAngle(double angleDeg) {
    std::lock_guard<std::mutex> lock(g_AudioMutex);
    if (!g_AudioInitialized || !g_pAudioBeam) return -2;

    if (angleDeg < -50.0) angleDeg = -50.0;
    if (angleDeg > 50.0) angleDeg = 50.0;
    double angleRad = angleDeg * (KINECT_PI / 180.0);
    HRESULT hr = g_pAudioBeam->SetBeam(angleRad);
    if (SUCCEEDED(hr)) {
        g_BeamAngle = angleDeg;
        return 0;
    }
    return (int)hr;
}

EXPORT int GetSoundSourceAngle(double* sourceAngle, double* confidence) {
    std::lock_guard<std::mutex> lock(g_AudioMutex);
    if (!sourceAngle || !confidence) return -1;
    if (!g_AudioInitialized || !g_pAudioBeam) return -2;

    double angleRad = 0.0;
    double conf = 0.0;
    HRESULT hr = g_pAudioBeam->GetPosition(&angleRad, &conf);
    if (SUCCEEDED(hr)) {
        g_SourceAngle = angleRad * (180.0 / KINECT_PI);
        g_SourceConfidence = conf;
        *sourceAngle = g_SourceAngle;
        *confidence = g_SourceConfidence;
        return 0;
    }
    return (int)hr;
}

// ============================================================================
// ACCELEROMETER & CAMERA SETTINGS
// ============================================================================

EXPORT int GetAccelerometer(void* pSensorPtr, float* x, float* y, float* z) {
    if (!pSensorPtr || !x || !y || !z) return -1;
    INuiSensor* pSensor = static_cast<INuiSensor*>(pSensorPtr);
    Vector4 reading;
    HRESULT hr = pSensor->NuiAccelerometerGetCurrentReading(&reading);
    if (SUCCEEDED(hr)) {
        *x = reading.x; *y = reading.y; *z = reading.z;
        return 0;
    }
    return (int)hr;
}

EXPORT int GetColorSettings(void* pSensorPtr, double* brightness, double* contrast) {
    if (!pSensorPtr || !brightness || !contrast) return -1;
    INuiSensor* pSensor = static_cast<INuiSensor*>(pSensorPtr);
    INuiColorCameraSettings* pSettings = NULL;
    HRESULT hr = pSensor->NuiGetColorCameraSettings(&pSettings);
    if (SUCCEEDED(hr) && pSettings) {
        pSettings->GetBrightness(brightness);
        pSettings->GetContrast(contrast);
        pSettings->Release();
        return 0;
    }
    return (int)hr;
}

EXPORT int SetColorSettings(void* pSensorPtr, double brightness, double contrast) {
    if (!pSensorPtr) return -1;
    INuiSensor* pSensor = static_cast<INuiSensor*>(pSensorPtr);
    INuiColorCameraSettings* pSettings = NULL;
    HRESULT hr = pSensor->NuiGetColorCameraSettings(&pSettings);
    if (SUCCEEDED(hr) && pSettings) {
        if (brightness >= 0) pSettings->SetBrightness(brightness);
        if (contrast >= 0) pSettings->SetContrast(contrast);
        pSettings->Release();
        return 0;
    }
    return (int)hr;
}

// ============================================================================
// VERSION INFO & CAPABILITIES
// ============================================================================

EXPORT const char* GetBridgeVersion() {
    return "KinectBridgeEnhanced v2.0 - ImpressionCore 2026";
}

EXPORT int GetFeatureFlags() {
    int flags = 0x08; // Bit 3: Candide-3 121-vertex SU+AU + mutex support compiled in
    if (g_pFaceTracker) flags |= 0x01;     // Face tracking active
    if (g_AudioInitialized) flags |= 0x02; // Audio active
    if (g_pAudioBeam) flags |= 0x04;       // Live INuiAudioBeam active
    return flags;
}
