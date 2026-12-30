/**
 * Enhanced Kinect Bridge v3.0 for ImpressionCore
 * ==============================================
 * - Fixes CORR-01: Dynamic color resolution/stride in FaceTrackLib, std::atomic<int>
 *   g_LinkedSkeletonIndex, and pure INuiSensor COM instance lifecycle (never mixing
 *   global C exports with INuiSensor methods).
 * - Implements NOV-03 (QA-05): Live 16 kHz 16-bit mono PCM streaming directly from
 *   Kinect's 4-mic INuiAudioBeam + Windows CLSID_CWMAudioAEC DMO (OPTIBEAM_ARRAY_AND_AEC
 *   with automatic OPTIBEAM_ARRAY_ONLY fallback when speakers are silent).
 * - Exports KinectNativeFrameV3 (1936-byte fixed C ABI) for standalone Rust FFI
 *   while preserving 100% backward compatibility with Python KinectConnector.
 */

#define KINECT_BRIDGE_EXPORTS
#define NOMINMAX

#include <windows.h>
#include <NuiApi.h>
#include <FaceTrackLib.h>
#include <dmo.h>
#include <mmreg.h>
#include <wmcodecdsp.h>
#include <uuids.h>
#include <mfapi.h>

#include <algorithm>
#include <atomic>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <mutex>
#include <vector>

#include "kinect_bridge_enhanced.h"

static const double KINECT_PI = 3.14159265358979323846;
static const DWORD KB_AUDIO_SAMPLE_RATE = 16000;
static const WORD KB_AUDIO_CHANNELS = 1;
static const WORD KB_AUDIO_BITS = 16;
static const WORD KB_AUDIO_BLOCK_ALIGN = 2;
static const DWORD KB_AUDIO_BYTES_PER_SEC = KB_AUDIO_SAMPLE_RATE * KB_AUDIO_BLOCK_ALIGN;
static const size_t KB_PCM_RING_CAPACITY = 32000; // 2.0 seconds @ 16 kHz

// Local GUID & PROPERTYKEY declarations to avoid fragile external uuid library dependencies.
static const PROPERTYKEY IC_MFPKEY_WMAAECMA_SYSTEM_MODE = {
    { 0x6f52c567, 0x0360, 0x4bd2, { 0x96, 0x17, 0xcc, 0xbf, 0x14, 0x21, 0xc9, 0x39 } }, 2
};
static const PROPERTYKEY IC_MFPKEY_WMAAECMA_FEATR_MODE = {
    { 0x6f52c567, 0x0360, 0x4bd2, { 0x96, 0x17, 0xcc, 0xbf, 0x14, 0x21, 0xc9, 0x39 } }, 5
};
static const GUID IC_IID_IMediaObject = {
    0xd8ad0f58, 0x5494, 0x4102, { 0x97, 0xc5, 0xec, 0x79, 0x8e, 0x59, 0xbc, 0xf4 }
};
static const GUID IC_IID_IMediaBuffer = {
    0x59eff8b9, 0x938c, 0x4a26, { 0x82, 0xf2, 0x95, 0xcb, 0x84, 0xcd, 0xc8, 0x37 }
};
static const GUID IC_IID_IPropertyStore = {
    0x886d8eeb, 0x8cf2, 0x4446, { 0x8d, 0x02, 0xcd, 0xba, 0x1d, 0xbd, 0xcf, 0x99 }
};
static const GUID IC_MEDIATYPE_Audio = {
    0x73647561, 0x0000, 0x0010, { 0x80, 0x00, 0x00, 0xaa, 0x00, 0x38, 0x9b, 0x71 }
};
static const GUID IC_MEDIASUBTYPE_PCM = {
    0x00000001, 0x0000, 0x0010, { 0x80, 0x00, 0x00, 0xaa, 0x00, 0x38, 0x9b, 0x71 }
};
static const GUID IC_FORMAT_WaveFormatEx = {
    0x05589f81, 0xc356, 0x11ce, { 0xbf, 0x01, 0x00, 0xaa, 0x00, 0x55, 0x59, 0x5a }
};

namespace {

class StaticPcmMediaBuffer final : public IMediaBuffer {
public:
    StaticPcmMediaBuffer() : m_length(0) {}

    STDMETHODIMP_(ULONG) AddRef() override { return 2; }
    STDMETHODIMP_(ULONG) Release() override { return 1; }
    STDMETHODIMP QueryInterface(REFIID riid, void** ppv) override {
        if (!ppv) return E_POINTER;
        if (riid == IID_IUnknown) {
            *ppv = static_cast<IUnknown*>(this);
            return S_OK;
        }
        if (riid == IC_IID_IMediaBuffer) {
            *ppv = static_cast<IMediaBuffer*>(this);
            return S_OK;
        }
        *ppv = nullptr;
        return E_NOINTERFACE;
    }

    STDMETHODIMP SetLength(DWORD length) override {
        if (length > sizeof(m_data)) return E_INVALIDARG;
        m_length = length;
        return S_OK;
    }
    STDMETHODIMP GetMaxLength(DWORD* pMaxLength) override {
        if (!pMaxLength) return E_POINTER;
        *pMaxLength = static_cast<DWORD>(sizeof(m_data));
        return S_OK;
    }
    STDMETHODIMP GetBufferAndLength(BYTE** ppBuffer, DWORD* pLength) override {
        if (ppBuffer) *ppBuffer = m_data;
        if (pLength) *pLength = m_length;
        return S_OK;
    }

    void Reset() { m_length = 0; }

private:
    BYTE m_data[KB_AUDIO_BYTES_PER_SEC];
    DWORD m_length;
};

uint64_t QueryMonotonicMicroseconds() {
    static LARGE_INTEGER freq = []() {
        LARGE_INTEGER f{};
        QueryPerformanceFrequency(&f);
        return f;
    }();
    LARGE_INTEGER counter{};
    QueryPerformanceCounter(&counter);
    if (freq.QuadPart <= 0) return 0;
    return static_cast<uint64_t>((counter.QuadPart * 1000000ULL) / static_cast<uint64_t>(freq.QuadPart));
}

float ComputeDepthReliefRmsMm(const uint16_t* depthD13P3, uint32_t width, uint32_t height) {
    if (!depthD13P3 || width < 16 || height < 16) return 0.0f;
    const uint32_t x0 = width / 4;
    const uint32_t x1 = (width * 3) / 4;
    const uint32_t y0 = height / 4;
    const uint32_t y1 = (height * 3) / 4;

    // Pass 1: compute centroid (meanX, meanY, meanZ) over valid depth samples [400..4000] mm
    double sumX = 0.0, sumY = 0.0, sumZ = 0.0;
    uint32_t count = 0;
    for (uint32_t y = y0; y < y1; y += 2) {
        const uint16_t* row = depthD13P3 + (y * width);
        for (uint32_t x = x0; x < x1; x += 2) {
            const uint16_t mm = static_cast<uint16_t>(row[x] >> 3);
            if (mm >= 400 && mm <= 4000) {
                sumX += static_cast<double>(x);
                sumY += static_cast<double>(y);
                sumZ += static_cast<double>(mm);
                ++count;
            }
        }
    }
    if (count < 24) return 0.0f;
    const double meanX = sumX / static_cast<double>(count);
    const double meanY = sumY / static_cast<double>(count);
    const double meanZ = sumZ / static_cast<double>(count);

    // Pass 2: OLS best-fit plane w = a*u + b*v (rejects flat AND arbitrarily tilted screens)
    double suu = 0.0, svv = 0.0, suv = 0.0, suw = 0.0, svw = 0.0;
    for (uint32_t y = y0; y < y1; y += 2) {
        const uint16_t* row = depthD13P3 + (y * width);
        const double v = static_cast<double>(y) - meanY;
        for (uint32_t x = x0; x < x1; x += 2) {
            const uint16_t mm = static_cast<uint16_t>(row[x] >> 3);
            if (mm >= 400 && mm <= 4000) {
                const double u = static_cast<double>(x) - meanX;
                const double w = static_cast<double>(mm) - meanZ;
                suu += u * u;
                svv += v * v;
                suv += u * v;
                suw += u * w;
                svw += v * w;
            }
        }
    }
    const double det = suu * svv - suv * suv;
    double a = 0.0, b = 0.0;
    if (det > 1e-6) {
        a = (svv * suw - suv * svw) / det;
        b = (suu * svw - suv * suw) / det;
    }

    // Pass 3: compute RMS plane-residual relief in mm
    double sumRes2 = 0.0;
    for (uint32_t y = y0; y < y1; y += 2) {
        const uint16_t* row = depthD13P3 + (y * width);
        const double v = static_cast<double>(y) - meanY;
        for (uint32_t x = x0; x < x1; x += 2) {
            const uint16_t mm = static_cast<uint16_t>(row[x] >> 3);
            if (mm >= 400 && mm <= 4000) {
                const double u = static_cast<double>(x) - meanX;
                const double w = static_cast<double>(mm) - meanZ;
                const double res = w - (a * u + b * v);
                sumRes2 += res * res;
            }
        }
    }
    return static_cast<float>(std::sqrt(std::max(0.0, sumRes2 / static_cast<double>(count))));
}

} // namespace

// ============================================================================
// GLOBAL SYNCHRONIZED STATE
// ============================================================================

static std::mutex g_SensorMutex;
static std::mutex g_FaceMutex;
static std::mutex g_AudioMutex;

// Face Tracking (CORR-01 fixed: dynamic resolution/stride)
static IFTFaceTracker* g_pFaceTracker = nullptr;
static IFTResult* g_pFTResult = nullptr;
static IFTImage* g_pVideoFrame = nullptr;
static IFTImage* g_pDepthFrame = nullptr;
static UINT g_VideoWidth = 640;
static UINT g_VideoHeight = 480;
static UINT g_DepthWidth = 320;
static UINT g_DepthHeight = 240;

// Atomic Face-Skeleton linkage (CORR-01 fixed: lock-free atomic)
static std::atomic<int> g_LinkedSkeletonIndex{ -1 };

// Audio DMO + Ring Buffer (NOV-03: 16 kHz mono PCM16 AEC + Beamforming)
static INuiAudioBeam* g_pAudioBeam = nullptr;
static IMediaObject* g_pAudioDMO = nullptr;
static IPropertyStore* g_pAudioProps = nullptr;
static StaticPcmMediaBuffer g_AudioMediaBuffer;
static bool g_AudioInitialized = false;
static bool g_AudioDmoStreamReady = false;
static int g_AudioSystemMode = 0;
static double g_BeamAngle = 0.0;
static double g_SourceAngle = 0.0;
static double g_SourceConfidence = 0.0;
static std::vector<int16_t> g_PcmRing(KB_PCM_RING_CAPACITY, 0);
static size_t g_PcmReadPos = 0;
static size_t g_PcmWritePos = 0;
static size_t g_PcmCount = 0;

// Standalone v3.0 Native Sensor Instance (Pure INuiSensor COM)
static INuiSensor* g_pOwnedSensor = nullptr;
static HANDLE g_hColorStream = nullptr;
static HANDLE g_hDepthStream = nullptr;
static bool g_NativeSkeletonEnabled = false;
static uint32_t g_NativeColorWidth = 640;
static uint32_t g_NativeColorHeight = 480;
static uint32_t g_NativeDepthWidth = 320;
static uint32_t g_NativeDepthHeight = 240;
static std::vector<uint8_t> g_LatestColorBgra;
static std::vector<uint16_t> g_LatestDepthD13P3;
static NUI_TRANSFORM_SMOOTH_PARAMETERS g_DefaultSmoothParams = { 0.5f, 0.5f, 0.5f, 0.05f, 0.04f };

// ============================================================================
// INTERNAL HELPERS
// ============================================================================

static int InitFaceTrackingLocked(int width, int height, const wchar_t* pszModelPath) {
    if (width <= 0 || height <= 0) return E_INVALIDARG;
    if (g_pFaceTracker) {
        if (g_VideoWidth == static_cast<UINT>(width) && g_VideoHeight == static_cast<UINT>(height)) {
            return 1;
        }
        if (g_pFTResult) { g_pFTResult->Release(); g_pFTResult = nullptr; }
        g_pFaceTracker->Release();
        g_pFaceTracker = nullptr;
    }

    g_pFaceTracker = FTCreateFaceTracker();
    if (!g_pFaceTracker) return -1;

    g_VideoWidth = static_cast<UINT>(width);
    g_VideoHeight = static_cast<UINT>(height);
    g_DepthWidth = 320;
    g_DepthHeight = 240;

    FT_CAMERA_CONFIG videoConfig = { g_VideoWidth, g_VideoHeight, NUI_CAMERA_COLOR_NOMINAL_FOCAL_LENGTH_IN_PIXELS * (g_VideoWidth / 640.0f) };
    FT_CAMERA_CONFIG depthConfig = { g_DepthWidth, g_DepthHeight, NUI_CAMERA_DEPTH_NOMINAL_FOCAL_LENGTH_IN_PIXELS };

    HRESULT hr = g_pFaceTracker->Initialize(&videoConfig, &depthConfig, nullptr, pszModelPath);
    if (FAILED(hr) && pszModelPath != nullptr) {
        hr = g_pFaceTracker->Initialize(&videoConfig, &depthConfig, nullptr, nullptr);
    }
    if (FAILED(hr)) {
        g_pFaceTracker->Release();
        g_pFaceTracker = nullptr;
        return static_cast<int>(hr);
    }

    hr = g_pFaceTracker->CreateFTResult(&g_pFTResult);
    if (FAILED(hr)) {
        g_pFaceTracker->Release();
        g_pFaceTracker = nullptr;
        return static_cast<int>(hr);
    }

    if (!g_pVideoFrame) g_pVideoFrame = FTCreateImage();
    if (!g_pDepthFrame) g_pDepthFrame = FTCreateImage();
    return 0;
}

static void ShutdownFaceTrackingLocked() {
    if (g_pFTResult) { g_pFTResult->Release(); g_pFTResult = nullptr; }
    if (g_pFaceTracker) { g_pFaceTracker->Release(); g_pFaceTracker = nullptr; }
    if (g_pVideoFrame) { g_pVideoFrame->Release(); g_pVideoFrame = nullptr; }
    if (g_pDepthFrame) { g_pDepthFrame->Release(); g_pDepthFrame = nullptr; }
}

static int ProcessFaceLocked(
    void* colorBuffer,
    UINT width,
    UINT height,
    UINT strideBytes,
    void* depthBuffer,
    const FT_VECTOR3D* pHint3D,
    float* outPose
) {
    if (!g_pFaceTracker || !g_pFTResult || !g_pVideoFrame) return -1;
    if (!colorBuffer || !outPose) return -2;
    if (width != g_VideoWidth || height != g_VideoHeight || strideBytes < width * 4) {
        return static_cast<int>(E_INVALIDARG);
    }

    g_pVideoFrame->Attach(width, height, colorBuffer, FTIMAGEFORMAT_UINT8_B8G8R8X8, strideBytes);
    if (depthBuffer && g_pDepthFrame) {
        g_pDepthFrame->Attach(g_DepthWidth, g_DepthHeight, depthBuffer, FTIMAGEFORMAT_UINT16_D13P3, g_DepthWidth * 2);
    }

    FT_SENSOR_DATA sensorData(
        g_pVideoFrame,
        (depthBuffer && g_pDepthFrame) ? g_pDepthFrame : nullptr,
        1.0f,
        nullptr
    );

    HRESULT hr = g_pFaceTracker->ContinueTracking(&sensorData, pHint3D, g_pFTResult);
    if (FAILED(hr) || FAILED(g_pFTResult->GetStatus())) {
        hr = g_pFaceTracker->StartTracking(&sensorData, nullptr, pHint3D, g_pFTResult);
    }

    if (SUCCEEDED(hr) && SUCCEEDED(g_pFTResult->GetStatus())) {
        float scale = 1.0f;
        float rotation[3] = { 0.0f, 0.0f, 0.0f };
        float translation[3] = { 0.0f, 0.0f, 0.0f };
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
    return static_cast<int>(FAILED(hr) ? hr : g_pFTResult->GetStatus());
}

static HRESULT ConfigureDmoPcmModeLocked(LONG systemMode) {
    if (!g_pAudioDMO || !g_pAudioProps) return E_POINTER;

    PROPVARIANT pv;
    PropVariantInit(&pv);
    pv.vt = VT_I4;
    pv.lVal = systemMode;
    HRESULT hr = g_pAudioProps->SetValue(IC_MFPKEY_WMAAECMA_SYSTEM_MODE, pv);
    PropVariantClear(&pv);
    if (FAILED(hr)) return hr;

    PropVariantInit(&pv);
    pv.vt = VT_BOOL;
    pv.boolVal = VARIANT_TRUE;
    g_pAudioProps->SetValue(IC_MFPKEY_WMAAECMA_FEATR_MODE, pv);
    PropVariantClear(&pv);

    WAVEFORMATEX wfx = {};
    wfx.wFormatTag = WAVE_FORMAT_PCM;
    wfx.nChannels = KB_AUDIO_CHANNELS;
    wfx.nSamplesPerSec = KB_AUDIO_SAMPLE_RATE;
    wfx.nAvgBytesPerSec = KB_AUDIO_BYTES_PER_SEC;
    wfx.nBlockAlign = KB_AUDIO_BLOCK_ALIGN;
    wfx.wBitsPerSample = KB_AUDIO_BITS;
    wfx.cbSize = 0;

    DMO_MEDIA_TYPE mt = {};
    mt.majortype = IC_MEDIATYPE_Audio;
    mt.subtype = IC_MEDIASUBTYPE_PCM;
    mt.bFixedSizeSamples = TRUE;
    mt.bTemporalCompression = FALSE;
    mt.lSampleSize = KB_AUDIO_BLOCK_ALIGN;
    mt.formattype = IC_FORMAT_WaveFormatEx;
    mt.cbFormat = sizeof(WAVEFORMATEX);
    mt.pbFormat = static_cast<BYTE*>(CoTaskMemAlloc(sizeof(WAVEFORMATEX)));
    if (!mt.pbFormat) return E_OUTOFMEMORY;
    std::memcpy(mt.pbFormat, &wfx, sizeof(WAVEFORMATEX));

    hr = g_pAudioDMO->SetOutputType(0, &mt, 0);
    CoTaskMemFree(mt.pbFormat);
    mt.pbFormat = nullptr;
    return hr;
}

static void PushPcmSamplesLocked(const int16_t* samples, size_t count) {
    for (size_t i = 0; i < count; ++i) {
        g_PcmRing[g_PcmWritePos] = samples[i];
        g_PcmWritePos = (g_PcmWritePos + 1) % KB_PCM_RING_CAPACITY;
        if (g_PcmCount == KB_PCM_RING_CAPACITY) {
            g_PcmReadPos = (g_PcmReadPos + 1) % KB_PCM_RING_CAPACITY;
        } else {
            ++g_PcmCount;
        }
    }
}

static HRESULT PumpDmoAudioLocked() {
    if (!g_AudioInitialized || !g_AudioDmoStreamReady || !g_pAudioDMO) return E_NOT_VALID_STATE;

    DMO_OUTPUT_DATA_BUFFER outBuf = {};
    outBuf.pBuffer = &g_AudioMediaBuffer;
    DWORD dwStatus = 0;
    HRESULT lastHr = S_OK;

    do {
        g_AudioMediaBuffer.Reset();
        outBuf.dwStatus = 0;
        HRESULT hr = g_pAudioDMO->ProcessOutput(0, 1, &outBuf, &dwStatus);
        if (FAILED(hr)) {
            // If OPTIBEAM_ARRAY_AND_AEC (4) fails because no speaker render stream is active,
            // fall back transparently to OPTIBEAM_ARRAY_ONLY (2) so 4-mic beamforming stays live.
            if (g_AudioSystemMode == 4) {
                g_pAudioDMO->FreeStreamingResources();
                if (SUCCEEDED(ConfigureDmoPcmModeLocked(2))) {
                    g_AudioSystemMode = 2;
                    g_AudioMediaBuffer.Reset();
                    outBuf.dwStatus = 0;
                    hr = g_pAudioDMO->ProcessOutput(0, 1, &outBuf, &dwStatus);
                }
            }
            if (FAILED(hr)) {
                lastHr = hr;
                break;
            }
        }

        BYTE* pBytes = nullptr;
        DWORD cbProduced = 0;
        if (hr != S_FALSE) {
            g_AudioMediaBuffer.GetBufferAndLength(&pBytes, &cbProduced);
        }
        if (pBytes && cbProduced >= 2) {
            const size_t sampleCount = cbProduced / sizeof(int16_t);
            PushPcmSamplesLocked(reinterpret_cast<const int16_t*>(pBytes), sampleCount);
        }
    } while (outBuf.dwStatus & DMO_OUTPUT_DATA_BUFFERF_INCOMPLETE);

    if (g_pAudioBeam) {
        double beamRad = 0.0;
        if (SUCCEEDED(g_pAudioBeam->GetBeam(&beamRad))) {
            g_BeamAngle = beamRad * (180.0 / KINECT_PI);
        }
        double srcRad = 0.0;
        double conf = 0.0;
        if (SUCCEEDED(g_pAudioBeam->GetPosition(&srcRad, &conf))) {
            g_SourceAngle = srcRad * (180.0 / KINECT_PI);
            g_SourceConfidence = conf;
        }
    }
    return lastHr;
}

static void ShutdownAudioCaptureLocked() {
    if (g_pAudioDMO) {
        g_pAudioDMO->FreeStreamingResources();
        g_pAudioDMO->Release();
        g_pAudioDMO = nullptr;
    }
    if (g_pAudioProps) {
        g_pAudioProps->Release();
        g_pAudioProps = nullptr;
    }
    if (g_pAudioBeam) {
        g_pAudioBeam->Release();
        g_pAudioBeam = nullptr;
    }
    g_AudioInitialized = false;
    g_AudioDmoStreamReady = false;
    g_AudioSystemMode = 0;
    g_BeamAngle = 0.0;
    g_SourceAngle = 0.0;
    g_SourceConfidence = 0.0;
    g_PcmReadPos = 0;
    g_PcmWritePos = 0;
    g_PcmCount = 0;
}

static int InitAudioCaptureInternalLocked(INuiSensor* pSensor, int32_t preferHardwareAec) {
    if (g_AudioInitialized && g_pAudioBeam) return 1;
    if (!pSensor) return -1;

    INuiAudioBeam* pAudioBeam = nullptr;
    HRESULT hr = pSensor->NuiGetAudioSource(&pAudioBeam);
    if (FAILED(hr) || !pAudioBeam) {
        return static_cast<int>(FAILED(hr) ? hr : E_FAIL);
    }
    g_pAudioBeam = pAudioBeam;
    g_AudioDmoStreamReady = false;
    g_AudioSystemMode = 0;

    if (SUCCEEDED(g_pAudioBeam->QueryInterface(IC_IID_IMediaObject, reinterpret_cast<void**>(&g_pAudioDMO))) && g_pAudioDMO) {
        if (SUCCEEDED(g_pAudioBeam->QueryInterface(IC_IID_IPropertyStore, reinterpret_cast<void**>(&g_pAudioProps))) && g_pAudioProps) {
            const LONG primaryMode = (preferHardwareAec != 0) ? 4 : 2;
            HRESULT cfgHr = ConfigureDmoPcmModeLocked(primaryMode);
            if (SUCCEEDED(cfgHr)) {
                g_AudioDmoStreamReady = true;
                g_AudioSystemMode = static_cast<int>(primaryMode);
            } else if (primaryMode == 4 && SUCCEEDED(ConfigureDmoPcmModeLocked(2))) {
                g_AudioDmoStreamReady = true;
                g_AudioSystemMode = 2;
            }
        }
    }

    g_PcmReadPos = 0;
    g_PcmWritePos = 0;
    g_PcmCount = 0;
    g_AudioInitialized = true;
    return 0;
}

// ============================================================================
// FACE TRACKING EXPORTS
// ============================================================================

extern "C" KB_API int InitFaceTracking(int width, int height, const wchar_t* pszModelPath) {
    std::lock_guard<std::mutex> lock(g_FaceMutex);
    return InitFaceTrackingLocked(width, height, pszModelPath);
}

extern "C" KB_API void ShutdownFaceTracking(void) {
    std::lock_guard<std::mutex> lock(g_FaceMutex);
    ShutdownFaceTrackingLocked();
}

extern "C" KB_API int ProcessFace(void* colorBuffer, void* depthBuffer, float* outPose) {
    std::lock_guard<std::mutex> lock(g_FaceMutex);
    return ProcessFaceLocked(colorBuffer, g_VideoWidth, g_VideoHeight, g_VideoWidth * 4, depthBuffer, nullptr, outPose);
}

extern "C" KB_API int ProcessFaceEx(
    void* colorBuffer,
    int width,
    int height,
    int strideBytes,
    void* depthBuffer,
    float* outPose
) {
    std::lock_guard<std::mutex> lock(g_FaceMutex);
    if (width <= 0 || height <= 0 || strideBytes <= 0) return static_cast<int>(E_INVALIDARG);
    return ProcessFaceLocked(
        colorBuffer,
        static_cast<UINT>(width),
        static_cast<UINT>(height),
        static_cast<UINT>(strideBytes),
        depthBuffer,
        nullptr,
        outPose
    );
}

extern "C" KB_API int GetFacePose(float* pitch, float* yaw, float* roll) {
    std::lock_guard<std::mutex> lock(g_FaceMutex);
    if (!g_pFTResult || !pitch || !yaw || !roll) return -1;
    if (FAILED(g_pFTResult->GetStatus())) return -2;

    float scale = 1.0f;
    float rotation[3] = { 0.0f, 0.0f, 0.0f };
    float translation[3] = { 0.0f, 0.0f, 0.0f };
    g_pFTResult->Get3DPose(&scale, rotation, translation);

    *pitch = rotation[0];
    *yaw = rotation[1];
    *roll = rotation[2];
    return 0;
}

static int ExtractFaceMeshLocked(float* points, int maxPoints) {
    if (!points || maxPoints <= 0 || !g_pFaceTracker || !g_pFTResult) return -1;
    if (FAILED(g_pFTResult->GetStatus())) return -2;

    FLOAT headScale = 1.0f;
    FLOAT* pSU = nullptr;
    UINT numSU = 0;
    BOOL suConverged = FALSE;
    if (FAILED(g_pFaceTracker->GetShapeUnits(&headScale, &pSU, &numSU, &suConverged))) {
        pSU = nullptr;
        numSU = 0;
    }

    FLOAT* pAU = nullptr;
    UINT numAU = 0;
    if (FAILED(g_pFTResult->GetAUCoefficients(&pAU, &numAU))) {
        pAU = nullptr;
        numAU = 0;
    }

    FLOAT poseScale = 1.0f;
    FLOAT rotation[3] = { 0.0f, 0.0f, 0.0f };
    FLOAT translation[3] = { 0.0f, 0.0f, 0.0f };
    if (FAILED(g_pFTResult->Get3DPose(&poseScale, rotation, translation))) {
        poseScale = 1.0f;
    }

    IFTModel* pModel = nullptr;
    HRESULT hr = g_pFaceTracker->GetFaceModel(&pModel);
    if (FAILED(hr) || !pModel) return -3;

    const UINT modelVerts = pModel->GetVertexCount();
    const UINT vertexCount = std::min(modelVerts, static_cast<UINT>(maxPoints));
    if (vertexCount == 0) {
        pModel->Release();
        return -4;
    }

    std::vector<FT_VECTOR3D> pts(modelVerts);
    hr = pModel->Get3DShape(pSU, numSU, pAU, numAU, poseScale, rotation, translation, pts.data(), modelVerts);
    if (SUCCEEDED(hr)) {
        for (UINT i = 0; i < vertexCount; ++i) {
            points[i * 3 + 0] = pts[i].x;
            points[i * 3 + 1] = pts[i].y;
            points[i * 3 + 2] = pts[i].z;
        }
    }
    pModel->Release();
    return SUCCEEDED(hr) ? static_cast<int>(vertexCount) : static_cast<int>(hr);
}

extern "C" KB_API int GetFaceMesh(float* points, int maxPoints) {
    std::lock_guard<std::mutex> lock(g_FaceMutex);
    return ExtractFaceMeshLocked(points, maxPoints);
}

extern "C" KB_API int GetFaceAnimationUnits(float* outAU, int maxAU) {
    std::lock_guard<std::mutex> lock(g_FaceMutex);
    if (!outAU || maxAU <= 0 || !g_pFTResult) return -1;
    if (FAILED(g_pFTResult->GetStatus())) return -2;

    FLOAT* pAU = nullptr;
    UINT numAU = 0;
    HRESULT hr = g_pFTResult->GetAUCoefficients(&pAU, &numAU);
    if (FAILED(hr) || !pAU) return -3;

    const UINT count = std::min(numAU, static_cast<UINT>(maxAU));
    for (UINT i = 0; i < count; ++i) {
        outAU[i] = pAU[i];
    }
    return static_cast<int>(count);
}

extern "C" KB_API int GetFaceShapeUnits(float* outSU, int maxSU, int* converged) {
    std::lock_guard<std::mutex> lock(g_FaceMutex);
    if (!outSU || maxSU <= 0 || !g_pFaceTracker || !g_pFTResult) return -1;
    if (FAILED(g_pFTResult->GetStatus())) return -2;

    FLOAT headScale = 1.0f;
    FLOAT* pSU = nullptr;
    UINT numSU = 0;
    BOOL suConverged = FALSE;
    HRESULT hr = g_pFaceTracker->GetShapeUnits(&headScale, &pSU, &numSU, &suConverged);
    if (FAILED(hr) || !pSU) return -3;

    if (converged) *converged = suConverged ? 1 : 0;
    const UINT count = std::min(numSU, static_cast<UINT>(maxSU));
    for (UINT i = 0; i < count; ++i) {
        outSU[i] = pSU[i];
    }
    return static_cast<int>(count);
}

extern "C" KB_API int LinkFaceToSkeleton(int skeletonIndex) {
    if (skeletonIndex < -1 || skeletonIndex >= NUI_SKELETON_COUNT) return -1;
    g_LinkedSkeletonIndex.store(skeletonIndex, std::memory_order_relaxed);
    return 0;
}

extern "C" KB_API int GetLinkedSkeletonIndex(void) {
    return g_LinkedSkeletonIndex.load(std::memory_order_relaxed);
}

// ============================================================================
// SKELETON TRACKING EXPORTS
// ============================================================================

struct SimpleSkeleton {
    float Head[3];
    float Neck[3];
    float HandLeft[3];
    float HandRight[3];
    int IsTracked;
    int SkeletonIndex;
};

extern "C" __declspec(dllexport) int GetSkeleton(void* pSensorPtr, SimpleSkeleton* outSkeleton, int timeoutMs) {
    if (!pSensorPtr || !outSkeleton) return -1;

    INuiSensor* pSensor = static_cast<INuiSensor*>(pSensorPtr);
    NUI_SKELETON_FRAME skeletonFrame = {};
    HRESULT hr = pSensor->NuiSkeletonGetNextFrame(timeoutMs, &skeletonFrame);
    if (FAILED(hr)) return static_cast<int>(hr);
    pSensor->NuiTransformSmooth(&skeletonFrame, &g_DefaultSmoothParams);

    const int linked = g_LinkedSkeletonIndex.load(std::memory_order_relaxed);
    const int startIdx = (linked >= 0) ? linked : 0;
    const int endIdx = (linked >= 0) ? linked + 1 : NUI_SKELETON_COUNT;

    for (int i = startIdx; i < endIdx && i < NUI_SKELETON_COUNT; ++i) {
        if (skeletonFrame.SkeletonData[i].eTrackingState == NUI_SKELETON_TRACKED) {
            const NUI_SKELETON_DATA& data = skeletonFrame.SkeletonData[i];
            auto copyVec = [](const Vector4& src, float* dst) {
                dst[0] = src.x; dst[1] = src.y; dst[2] = src.z;
            };
            copyVec(data.SkeletonPositions[NUI_SKELETON_POSITION_HEAD], outSkeleton->Head);
            copyVec(data.SkeletonPositions[NUI_SKELETON_POSITION_SHOULDER_CENTER], outSkeleton->Neck);
            copyVec(data.SkeletonPositions[NUI_SKELETON_POSITION_HAND_LEFT], outSkeleton->HandLeft);
            copyVec(data.SkeletonPositions[NUI_SKELETON_POSITION_HAND_RIGHT], outSkeleton->HandRight);
            outSkeleton->IsTracked = 1;
            outSkeleton->SkeletonIndex = i;
            return 0;
        }
    }

    outSkeleton->IsTracked = 0;
    outSkeleton->SkeletonIndex = -1;
    return 0;
}

extern "C" KB_API int GetFullSkeleton(
    void* pSensorPtr,
    float* outJoints60,
    int* outStates20,
    int* outSkeletonIndex,
    int timeoutMs
) {
    if (!pSensorPtr || !outJoints60 || !outStates20) return -1;

    INuiSensor* pSensor = static_cast<INuiSensor*>(pSensorPtr);
    NUI_SKELETON_FRAME skeletonFrame = {};
    HRESULT hr = pSensor->NuiSkeletonGetNextFrame(timeoutMs, &skeletonFrame);
    if (FAILED(hr)) return static_cast<int>(hr);
    pSensor->NuiTransformSmooth(&skeletonFrame, &g_DefaultSmoothParams);

    const int linked = g_LinkedSkeletonIndex.load(std::memory_order_relaxed);
    const int startIdx = (linked >= 0) ? linked : 0;
    const int endIdx = (linked >= 0) ? linked + 1 : NUI_SKELETON_COUNT;

    for (int i = startIdx; i < endIdx && i < NUI_SKELETON_COUNT; ++i) {
        if (skeletonFrame.SkeletonData[i].eTrackingState == NUI_SKELETON_TRACKED) {
            const NUI_SKELETON_DATA& data = skeletonFrame.SkeletonData[i];
            for (int j = 0; j < NUI_SKELETON_POSITION_COUNT; ++j) {
                outJoints60[j * 3 + 0] = data.SkeletonPositions[j].x;
                outJoints60[j * 3 + 1] = data.SkeletonPositions[j].y;
                outJoints60[j * 3 + 2] = data.SkeletonPositions[j].z;
                outStates20[j] = static_cast<int>(data.eSkeletonPositionTrackingState[j]);
            }
            if (outSkeletonIndex) *outSkeletonIndex = i;
            return 1;
        }
    }

    if (outSkeletonIndex) *outSkeletonIndex = -1;
    return 0;
}

// ============================================================================
// AUDIO CAPTURE & 16 KHZ HARDWARE-AEC PCM STREAMING EXPORTS
// ============================================================================

extern "C" KB_API int InitAudioCapture(void* pSensorPtr) {
    std::lock_guard<std::mutex> lock(g_AudioMutex);
    return InitAudioCaptureInternalLocked(static_cast<INuiSensor*>(pSensorPtr), 1);
}

extern "C" KB_API int InitAudioCaptureEx(void* pSensorPtr, int32_t preferHardwareAec) {
    std::lock_guard<std::mutex> lock(g_AudioMutex);
    return InitAudioCaptureInternalLocked(static_cast<INuiSensor*>(pSensorPtr), preferHardwareAec);
}

extern "C" KB_API void ShutdownAudioCapture(void) {
    std::lock_guard<std::mutex> lock(g_AudioMutex);
    ShutdownAudioCaptureLocked();
}

extern "C" KB_API int GetAudioSystemMode(void) {
    std::lock_guard<std::mutex> lock(g_AudioMutex);
    return g_AudioSystemMode;
}

extern "C" KB_API int ReadAudioSamplesPCM16(
    int16_t* outSamples,
    int32_t maxSamples,
    double* outBeamDeg,
    double* outSourceDeg,
    double* outConfidence
) {
    if (!outSamples || maxSamples <= 0) return -1;
    std::lock_guard<std::mutex> lock(g_AudioMutex);
    if (!g_AudioInitialized) return -2;

    PumpDmoAudioLocked();

    const size_t toRead = std::min(g_PcmCount, static_cast<size_t>(maxSamples));
    for (size_t i = 0; i < toRead; ++i) {
        outSamples[i] = g_PcmRing[g_PcmReadPos];
        g_PcmReadPos = (g_PcmReadPos + 1) % KB_PCM_RING_CAPACITY;
    }
    g_PcmCount -= toRead;

    if (outBeamDeg) *outBeamDeg = g_BeamAngle;
    if (outSourceDeg) *outSourceDeg = g_SourceAngle;
    if (outConfidence) *outConfidence = g_SourceConfidence;
    return static_cast<int>(toRead);
}

extern "C" KB_API int GetBeamAngle(double* beamAngle) {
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
    return static_cast<int>(hr);
}

extern "C" KB_API int SetBeamAngle(double angleDeg) {
    std::lock_guard<std::mutex> lock(g_AudioMutex);
    if (!g_AudioInitialized || !g_pAudioBeam) return -2;

    const double clamped = std::max(-50.0, std::min(50.0, angleDeg));
    const double angleRad = clamped * (KINECT_PI / 180.0);
    HRESULT hr = g_pAudioBeam->SetBeam(angleRad);
    if (SUCCEEDED(hr)) {
        g_BeamAngle = clamped;
        return 0;
    }
    return static_cast<int>(hr);
}

extern "C" KB_API int GetSoundSourceAngle(double* sourceAngle, double* confidence) {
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
    return static_cast<int>(hr);
}

// ============================================================================
// STANDALONE NATIVE SENSOR LIFECYCLE (v3.0 PURE INuiSensor COM FOR RUST FFI)
// ============================================================================

extern "C" KB_API int NativeSensorGetCount(int32_t* outCount) {
    if (!outCount) return -1;
    int count = 0;
    HRESULT hr = NuiGetSensorCount(&count);
    if (FAILED(hr)) {
        *outCount = 0;
        return static_cast<int>(hr);
    }
    *outCount = static_cast<int32_t>(count);
    return 0;
}

static DWORD g_OwnedSensorComThreadId = 0;
static bool g_OwnedSensorComInitialized = false;

static void NativeSensorCloseLocked() {
    {
        std::lock_guard<std::mutex> audioLock(g_AudioMutex);
        ShutdownAudioCaptureLocked();
    }
    {
        std::lock_guard<std::mutex> faceLock(g_FaceMutex);
        ShutdownFaceTrackingLocked();
    }
    if (g_pOwnedSensor) {
        g_pOwnedSensor->NuiShutdown();
        g_pOwnedSensor->Release();
        g_pOwnedSensor = nullptr;
    }
    g_hColorStream = nullptr;
    g_hDepthStream = nullptr;
    g_NativeSkeletonEnabled = false;
    g_LatestColorBgra.clear();
    g_LatestDepthD13P3.clear();
    if (g_OwnedSensorComInitialized && GetCurrentThreadId() == g_OwnedSensorComThreadId) {
        CoUninitialize();
        g_OwnedSensorComInitialized = false;
        g_OwnedSensorComThreadId = 0;
    }
}

extern "C" KB_API void NativeSensorClose(void) {
    std::lock_guard<std::mutex> lock(g_SensorMutex);
    NativeSensorCloseLocked();
}

extern "C" KB_API int NativeSensorIsOpen(void) {
    std::lock_guard<std::mutex> lock(g_SensorMutex);
    return (g_pOwnedSensor != nullptr) ? 1 : 0;
}

extern "C" KB_API int NativeSensorOpen(
    int32_t sensorIndex,
    int32_t preferHardwareAec,
    const wchar_t* pszModelDir
) {
    std::lock_guard<std::mutex> lock(g_SensorMutex);
    NativeSensorCloseLocked();

    HRESULT hrCom = CoInitializeEx(nullptr, COINIT_APARTMENTTHREADED);
    const bool uninitCom = (hrCom == S_OK || hrCom == S_FALSE);

    INuiSensor* pSensor = nullptr;
    HRESULT hr = NuiCreateSensorByIndex(sensorIndex, &pSensor);
    if (FAILED(hr) || !pSensor) {
        if (uninitCom) CoUninitialize();
        return static_cast<int>(FAILED(hr) ? hr : E_FAIL);
    }

    hr = pSensor->NuiStatus();
    if (hr != S_OK) {
        pSensor->Release();
        if (uninitCom) CoUninitialize();
        return static_cast<int>(hr);
    }

    const DWORD initConfigs[] = {
        NUI_INITIALIZE_FLAG_USES_COLOR | NUI_INITIALIZE_FLAG_USES_DEPTH | NUI_INITIALIZE_FLAG_USES_SKELETON | NUI_INITIALIZE_FLAG_USES_AUDIO,
        NUI_INITIALIZE_FLAG_USES_COLOR | NUI_INITIALIZE_FLAG_USES_DEPTH | NUI_INITIALIZE_FLAG_USES_SKELETON,
        NUI_INITIALIZE_FLAG_USES_COLOR | NUI_INITIALIZE_FLAG_USES_DEPTH,
    };

    bool initOk = false;
    for (DWORD flags : initConfigs) {
        hr = pSensor->NuiInitialize(flags);
        if (SUCCEEDED(hr)) {
            initOk = true;
            break;
        }
    }
    if (!initOk) {
        pSensor->Release();
        if (uninitCom) CoUninitialize();
        return static_cast<int>(hr);
    }

    // Open Color Stream strictly on pSensor COM instance (640x480 first, 320x240 fallback)
    g_hColorStream = nullptr;
    if (SUCCEEDED(pSensor->NuiImageStreamOpen(
            NUI_IMAGE_TYPE_COLOR,
            NUI_IMAGE_RESOLUTION_640x480,
            0,
            2,
            nullptr,
            &g_hColorStream))) {
        g_NativeColorWidth = 640;
        g_NativeColorHeight = 480;
    } else if (SUCCEEDED(pSensor->NuiImageStreamOpen(
            NUI_IMAGE_TYPE_COLOR,
            NUI_IMAGE_RESOLUTION_320x240,
            0,
            2,
            nullptr,
            &g_hColorStream))) {
        g_NativeColorWidth = 320;
        g_NativeColorHeight = 240;
    }

    // Open Depth Stream strictly on pSensor COM instance (320x240 D13P3)
    g_hDepthStream = nullptr;
    if (SUCCEEDED(pSensor->NuiImageStreamOpen(
            NUI_IMAGE_TYPE_DEPTH,
            NUI_IMAGE_RESOLUTION_320x240,
            0,
            2,
            nullptr,
            &g_hDepthStream))) {
        g_NativeDepthWidth = 320;
        g_NativeDepthHeight = 240;
    }

    // Enable Skeleton strictly on pSensor COM instance
    g_NativeSkeletonEnabled = SUCCEEDED(pSensor->NuiSkeletonTrackingEnable(nullptr, 0));
    g_pOwnedSensor = pSensor;
    g_OwnedSensorComInitialized = uninitCom;
    g_OwnedSensorComThreadId = uninitCom ? GetCurrentThreadId() : 0;

    g_LatestColorBgra.assign(static_cast<size_t>(g_NativeColorWidth) * g_NativeColorHeight * 4, 0);
    g_LatestDepthD13P3.assign(static_cast<size_t>(g_NativeDepthWidth) * g_NativeDepthHeight, 0);

    {
        std::lock_guard<std::mutex> faceLock(g_FaceMutex);
        InitFaceTrackingLocked(
            static_cast<int>(g_NativeColorWidth),
            static_cast<int>(g_NativeColorHeight),
            pszModelDir
        );
    }
    {
        std::lock_guard<std::mutex> audioLock(g_AudioMutex);
        InitAudioCaptureInternalLocked(pSensor, preferHardwareAec);
    }
    return 0;
}

extern "C" KB_API int NativeSensorPollFrame(KinectNativeFrameV3* outFrame) {
    if (!outFrame) return -1;
    std::lock_guard<std::mutex> lock(g_SensorMutex);
    if (!g_pOwnedSensor) return -2;

    std::memset(outFrame, 0, sizeof(KinectNativeFrameV3));
    outFrame->struct_size = sizeof(KinectNativeFrameV3);
    outFrame->timestamp_us = QueryMonotonicMicroseconds();
    outFrame->color_width = g_NativeColorWidth;
    outFrame->color_height = g_NativeColorHeight;
    outFrame->depth_width = g_NativeDepthWidth;
    outFrame->depth_height = g_NativeDepthHeight;
    outFrame->skeleton_index = -1;

    bool hasFreshColor = false;
    bool hasFreshDepth = false;

    // 1. Poll Color BGRA
    if (g_hColorStream) {
        NUI_IMAGE_FRAME imgFrame = {};
        if (SUCCEEDED(g_pOwnedSensor->NuiImageStreamGetNextFrame(g_hColorStream, 0, &imgFrame))) {
            INuiFrameTexture* pTex = imgFrame.pFrameTexture;
            if (pTex) {
                NUI_LOCKED_RECT rect = {};
                if (SUCCEEDED(pTex->LockRect(0, &rect, nullptr, 0))) {
                    const size_t expectedBytes = static_cast<size_t>(g_NativeColorWidth) * g_NativeColorHeight * 4;
                    if (rect.pBits && rect.Pitch == static_cast<INT>(g_NativeColorWidth * 4) && g_LatestColorBgra.size() == expectedBytes) {
                        std::memcpy(g_LatestColorBgra.data(), rect.pBits, expectedBytes);
                        hasFreshColor = true;
                        outFrame->frame_flags |= KB_FRAME_HAS_COLOR;
                    }
                    pTex->UnlockRect(0);
                }
            }
            g_pOwnedSensor->NuiImageStreamReleaseFrame(g_hColorStream, &imgFrame);
        }
    }

    // 2. Poll Depth D13P3
    if (g_hDepthStream) {
        NUI_IMAGE_FRAME depthFrame = {};
        if (SUCCEEDED(g_pOwnedSensor->NuiImageStreamGetNextFrame(g_hDepthStream, 0, &depthFrame))) {
            INuiFrameTexture* pTex = depthFrame.pFrameTexture;
            if (pTex) {
                NUI_LOCKED_RECT rect = {};
                if (SUCCEEDED(pTex->LockRect(0, &rect, nullptr, 0))) {
                    const size_t expectedPixels = static_cast<size_t>(g_NativeDepthWidth) * g_NativeDepthHeight;
                    if (rect.pBits && rect.Pitch == static_cast<INT>(g_NativeDepthWidth * 2) && g_LatestDepthD13P3.size() == expectedPixels) {
                        std::memcpy(g_LatestDepthD13P3.data(), rect.pBits, expectedPixels * sizeof(uint16_t));
                        hasFreshDepth = true;
                        outFrame->frame_flags |= KB_FRAME_HAS_DEPTH;
                    }
                    pTex->UnlockRect(0);
                }
            }
            g_pOwnedSensor->NuiImageStreamReleaseFrame(g_hDepthStream, &depthFrame);
        }
    }

    if (!g_LatestDepthD13P3.empty()) {
        outFrame->depth_liveness_rms_mm = ComputeDepthReliefRmsMm(
            g_LatestDepthD13P3.data(),
            g_NativeDepthWidth,
            g_NativeDepthHeight
        );
    }

    // 3. Poll 20-Joint Smoothed Skeleton + Hint for FaceTrackLib
    FT_VECTOR3D hint3D[2] = {};
    bool hasHeadNeckHint = false;
    if (g_NativeSkeletonEnabled) {
        NUI_SKELETON_FRAME skelFrame = {};
        if (SUCCEEDED(g_pOwnedSensor->NuiSkeletonGetNextFrame(0, &skelFrame))) {
            g_pOwnedSensor->NuiTransformSmooth(&skelFrame, &g_DefaultSmoothParams);
            const int linked = g_LinkedSkeletonIndex.load(std::memory_order_relaxed);
            const int startIdx = (linked >= 0) ? linked : 0;
            const int endIdx = (linked >= 0) ? linked + 1 : NUI_SKELETON_COUNT;
            for (int i = startIdx; i < endIdx && i < NUI_SKELETON_COUNT; ++i) {
                if (skelFrame.SkeletonData[i].eTrackingState == NUI_SKELETON_TRACKED) {
                    const NUI_SKELETON_DATA& sd = skelFrame.SkeletonData[i];
                    outFrame->skeleton_tracked = 1;
                    outFrame->skeleton_index = i;
                    outFrame->frame_flags |= KB_FRAME_HAS_SKELETON;
                    for (int j = 0; j < NUI_SKELETON_POSITION_COUNT; ++j) {
                        outFrame->skeleton_joints[j * 3 + 0] = sd.SkeletonPositions[j].x;
                        outFrame->skeleton_joints[j * 3 + 1] = sd.SkeletonPositions[j].y;
                        outFrame->skeleton_joints[j * 3 + 2] = sd.SkeletonPositions[j].z;
                        outFrame->skeleton_states[j] = static_cast<int32_t>(sd.eSkeletonPositionTrackingState[j]);
                    }
                    if (sd.eSkeletonPositionTrackingState[NUI_SKELETON_POSITION_SHOULDER_CENTER] != NUI_SKELETON_POSITION_NOT_TRACKED &&
                        sd.eSkeletonPositionTrackingState[NUI_SKELETON_POSITION_HEAD] != NUI_SKELETON_POSITION_NOT_TRACKED) {
                        hint3D[0] = {
                            sd.SkeletonPositions[NUI_SKELETON_POSITION_SHOULDER_CENTER].x,
                            sd.SkeletonPositions[NUI_SKELETON_POSITION_SHOULDER_CENTER].y,
                            sd.SkeletonPositions[NUI_SKELETON_POSITION_SHOULDER_CENTER].z
                        };
                        hint3D[1] = {
                            sd.SkeletonPositions[NUI_SKELETON_POSITION_HEAD].x,
                            sd.SkeletonPositions[NUI_SKELETON_POSITION_HEAD].y,
                            sd.SkeletonPositions[NUI_SKELETON_POSITION_HEAD].z
                        };
                        hasHeadNeckHint = true;
                    }
                    break;
                }
            }
        }
    }

    // 4. Run Candide-3 Face Tracking when color buffer is populated
    if ((hasFreshColor || hasFreshDepth) && !g_LatestColorBgra.empty()) {
        std::lock_guard<std::mutex> faceLock(g_FaceMutex);
        void* depthPtr = g_LatestDepthD13P3.empty() ? nullptr : g_LatestDepthD13P3.data();
        const int faceRc = ProcessFaceLocked(
            g_LatestColorBgra.data(),
            g_NativeColorWidth,
            g_NativeColorHeight,
            g_NativeColorWidth * 4,
            depthPtr,
            hasHeadNeckHint ? hint3D : nullptr,
            outFrame->head_pose
        );
        if (faceRc == 0) {
            outFrame->frame_flags |= KB_FRAME_HAS_FACE;
            FLOAT* pAU = nullptr;
            UINT numAU = 0;
            if (SUCCEEDED(g_pFTResult->GetAUCoefficients(&pAU, &numAU)) && pAU) {
                const UINT auCount = std::min(numAU, 6u);
                for (UINT k = 0; k < auCount; ++k) outFrame->animation_units[k] = pAU[k];
            }
            FLOAT headScale = 1.0f;
            FLOAT* pSU = nullptr;
            UINT numSU = 0;
            BOOL converged = FALSE;
            if (SUCCEEDED(g_pFaceTracker->GetShapeUnits(&headScale, &pSU, &numSU, &converged)) && pSU) {
                outFrame->su_converged = converged ? 1 : 0;
                const UINT suCount = std::min(numSU, 11u);
                for (UINT k = 0; k < suCount; ++k) outFrame->shape_units[k] = pSU[k];
            }
            const int vCount = ExtractFaceMeshLocked(outFrame->face_vertices, 121);
            outFrame->face_vertex_count = (vCount > 0) ? vCount : 0;
        }
    }

    // 5. Pump Audio DMO & Spatial DOA
    {
        std::lock_guard<std::mutex> audioLock(g_AudioMutex);
        if (g_AudioInitialized) {
            PumpDmoAudioLocked();
            outFrame->frame_flags |= KB_FRAME_HAS_AUDIO;
            outFrame->audio_beam_deg = static_cast<float>(g_BeamAngle);
            outFrame->audio_doa_deg = static_cast<float>(g_SourceAngle);
            outFrame->audio_confidence = static_cast<float>(g_SourceConfidence);
            outFrame->audio_aec_mode = static_cast<uint32_t>(g_AudioSystemMode);
        }
    }

    return 0;
}

extern "C" KB_API int NativeSensorCopyColorBGRA(
    uint8_t* outBgra,
    int32_t maxBytes,
    int32_t* outWidth,
    int32_t* outHeight
) {
    if (!outBgra || maxBytes <= 0) return -1;
    std::lock_guard<std::mutex> lock(g_SensorMutex);
    if (!g_pOwnedSensor || g_LatestColorBgra.empty()) return -2;
    if (static_cast<size_t>(maxBytes) < g_LatestColorBgra.size()) return -3;

    std::memcpy(outBgra, g_LatestColorBgra.data(), g_LatestColorBgra.size());
    if (outWidth) *outWidth = static_cast<int32_t>(g_NativeColorWidth);
    if (outHeight) *outHeight = static_cast<int32_t>(g_NativeColorHeight);
    return static_cast<int>(g_LatestColorBgra.size());
}

extern "C" KB_API int NativeSensorCopyDepthD13P3(
    uint16_t* outDepth,
    int32_t maxPixels,
    int32_t* outWidth,
    int32_t* outHeight
) {
    if (!outDepth || maxPixels <= 0) return -1;
    std::lock_guard<std::mutex> lock(g_SensorMutex);
    if (!g_pOwnedSensor || g_LatestDepthD13P3.empty()) return -2;
    if (static_cast<size_t>(maxPixels) < g_LatestDepthD13P3.size()) return -3;

    std::memcpy(outDepth, g_LatestDepthD13P3.data(), g_LatestDepthD13P3.size() * sizeof(uint16_t));
    if (outWidth) *outWidth = static_cast<int32_t>(g_NativeDepthWidth);
    if (outHeight) *outHeight = static_cast<int32_t>(g_NativeDepthHeight);
    return static_cast<int>(g_LatestDepthD13P3.size());
}

extern "C" KB_API int NativeSensorSetTilt(int32_t angleDeg) {
    std::lock_guard<std::mutex> lock(g_SensorMutex);
    if (!g_pOwnedSensor) return -2;
    const LONG clamped = static_cast<LONG>(std::max(-27, std::min(27, static_cast<int>(angleDeg))));
    return static_cast<int>(g_pOwnedSensor->NuiCameraElevationSetAngle(clamped));
}

// ============================================================================
// ACCELEROMETER, COLOR SETTINGS & VERSION EXPORTS
// ============================================================================

extern "C" KB_API int GetAccelerometer(void* pSensorPtr, float* x, float* y, float* z) {
    if (!pSensorPtr || !x || !y || !z) return -1;
    INuiSensor* pSensor = static_cast<INuiSensor*>(pSensorPtr);
    Vector4 reading = {};
    HRESULT hr = pSensor->NuiAccelerometerGetCurrentReading(&reading);
    if (SUCCEEDED(hr)) {
        *x = reading.x;
        *y = reading.y;
        *z = reading.z;
        return 0;
    }
    return static_cast<int>(hr);
}

extern "C" KB_API int GetColorSettings(void* pSensorPtr, double* brightness, double* contrast) {
    if (!pSensorPtr || !brightness || !contrast) return -1;
    INuiSensor* pSensor = static_cast<INuiSensor*>(pSensorPtr);
    INuiColorCameraSettings* pSettings = nullptr;
    HRESULT hr = pSensor->NuiGetColorCameraSettings(&pSettings);
    if (SUCCEEDED(hr) && pSettings) {
        pSettings->GetBrightness(brightness);
        pSettings->GetContrast(contrast);
        pSettings->Release();
        return 0;
    }
    return static_cast<int>(hr);
}

extern "C" KB_API int SetColorSettings(void* pSensorPtr, double brightness, double contrast) {
    if (!pSensorPtr) return -1;
    INuiSensor* pSensor = static_cast<INuiSensor*>(pSensorPtr);
    INuiColorCameraSettings* pSettings = nullptr;
    HRESULT hr = pSensor->NuiGetColorCameraSettings(&pSettings);
    if (SUCCEEDED(hr) && pSettings) {
        if (brightness >= 0.0) pSettings->SetBrightness(brightness);
        if (contrast >= 0.0) pSettings->SetContrast(contrast);
        pSettings->Release();
        return 0;
    }
    return static_cast<int>(hr);
}

extern "C" KB_API const char* GetBridgeVersion(void) {
    return "KinectBridgeEnhanced v3.0 - ImpressionCore Native C++20/Rust FFI";
}

extern "C" KB_API int GetFeatureFlags(void) {
    int flags = 0x08 | 0x10 | 0x20; // Bit 3: Candide-3 121-pt, Bit 4: DMO 16kHz PCM, Bit 5: NativeSensorV3 ABI
    if (g_pFaceTracker) flags |= 0x01;
    if (g_AudioInitialized) flags |= 0x02;
    if (g_pAudioBeam) flags |= 0x04;
    if (g_AudioDmoStreamReady) flags |= 0x40;
    return flags;
}
