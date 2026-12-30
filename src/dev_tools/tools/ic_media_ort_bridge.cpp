/**
 * ImpressionCore Universal UVC RGB Camera, WASAPI Duplex Audio & ONNX Runtime Bridge v2.0
 * =======================================================================================
 * - Fixes Win32 `OleInitialize` `RPC_E_CHANGED_MODE` by using STA-compatible `ScopedComApartment`
 *   on caller threads (never forcing `COINIT_MULTITHREADED` onto the main `winit` UI thread).
 * - Adds dedicated-thread Win32 WASAPI Shared-Mode Speaker Playback (`AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM`)
 *   with instant `<2 ms` Barge-In Flush and live speaker RMS/clock telemetry for 60 FPS lip-sync.
 * - Adds dedicated-thread Win32 WASAPI 16 kHz Mono Microphone Capture for universal full-duplex VAD/STT.
 */

#define IC_MEDIA_ORT_EXPORTS
#define NOMINMAX

#include <windows.h>
#include <mfapi.h>
#include <mfidl.h>
#include <mfreadwrite.h>
#include <mferror.h>
#include <mmdeviceapi.h>
#include <Audioclient.h>
#include <propsys.h>

#include <algorithm>
#include <cctype>
#include <atomic>
#include <chrono>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <deque>
#include <memory>
#include <mutex>
#include <string>
#include <thread>
#include <unordered_map>
#include <vector>

#include "third_party/onnxruntime_c_api.h"
#include "ic_media_ort_bridge.h"

#ifndef AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
#define AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM 0x80000000
#endif
#ifndef AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY
#define AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY 0x08000000
#endif

namespace {

constexpr int BS_BROW_DOWN_L = 0;
constexpr int BS_BROW_DOWN_R = 1;
constexpr int BS_BROW_INNER_UP = 2;
constexpr int BS_BROW_OUTER_UP_L = 3;
constexpr int BS_BROW_OUTER_UP_R = 4;
constexpr int BS_EYE_BLINK_L = 8;
constexpr int BS_EYE_BLINK_R = 9;
constexpr int BS_JAW_OPEN = 24;
constexpr int BS_MOUTH_CLOSE = 26;
constexpr int BS_MOUTH_FROWN_L = 29;
constexpr int BS_MOUTH_FROWN_R = 30;
constexpr int BS_MOUTH_FUNNEL = 31;
constexpr int BS_MOUTH_LOWER_DOWN_L = 33;
constexpr int BS_MOUTH_LOWER_DOWN_R = 34;
constexpr int BS_MOUTH_PUCKER = 37;
constexpr int BS_MOUTH_SMILE_L = 43;
constexpr int BS_MOUTH_SMILE_R = 44;

inline float Clamp01(float v) {
    return std::max(0.0f, std::min(1.0f, v));
}

uint64_t QueryMicroseconds() {
    static LARGE_INTEGER freq = []() {
        LARGE_INTEGER f{};
        QueryPerformanceFrequency(&f);
        return f;
    }();
    LARGE_INTEGER now{};
    QueryPerformanceCounter(&now);
    return (freq.QuadPart > 0)
        ? static_cast<uint64_t>((now.QuadPart * 1000000ULL) / static_cast<uint64_t>(freq.QuadPart))
        : 0ULL;
}

/**
 * STA-friendly per-call COM scope:
 * - If the calling thread has NOT initialized COM yet, temporarily enters STA and balances `CoUninitialize()`
 *   on return so `winit`'s `OleInitialize` on the main UI thread ALWAYS succeeds without `RPC_E_CHANGED_MODE`.
 * - If the calling thread is already STA (`S_FALSE`), balances the refcount cleanly.
 * - If the calling thread is an MTA worker (`RPC_E_CHANGED_MODE`), uses its existing MTA untouched.
 */
class ScopedComApartment {
public:
    ScopedComApartment() {
        HRESULT hr = CoInitializeEx(nullptr, COINIT_APARTMENTTHREADED);
        m_uninit = (hr == S_OK || hr == S_FALSE);
    }
    ~ScopedComApartment() {
        if (m_uninit) {
            CoUninitialize();
        }
    }

private:
    bool m_uninit = false;
};

class MfRuntimeManager {
public:
    bool EnsureStarted() {
        std::lock_guard<std::mutex> lock(m_mutex);
        if (!m_started) {
            m_started = SUCCEEDED(MFStartup(MF_VERSION, MFSTARTUP_LITE));
        }
        return m_started;
    }

private:
    std::mutex m_mutex;
    bool m_started = false;
};

MfRuntimeManager& MediaFoundation() {
    static MfRuntimeManager mgr;
    return mgr;
}

HRESULT EnumVideoCaptureDevices(IMFActivate*** pppDevices, UINT32* pCount) {
    if (!MediaFoundation().EnsureStarted()) return E_FAIL;
    IMFAttributes* pAttr = nullptr;
    HRESULT hr = MFCreateAttributes(&pAttr, 1);
    if (FAILED(hr)) return hr;

    hr = pAttr->SetGUID(
        MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE,
        MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID
    );
    if (SUCCEEDED(hr)) {
        hr = MFEnumDeviceSources(pAttr, pppDevices, pCount);
    }
    pAttr->Release();
    return hr;
}

void FreeActivateList(IMFActivate** ppDevices, UINT32 count) {
    if (!ppDevices) return;
    for (UINT32 i = 0; i < count; ++i) {
        if (ppDevices[i]) ppDevices[i]->Release();
    }
    CoTaskMemFree(ppDevices);
}

// ============================================================================
// MEDIA FOUNDATION UVC CAMERA STATE (DEDICATED WORKER THREAD — ZERO STA UB)
// ============================================================================

std::mutex g_UvcLifecycleMutex;
std::mutex g_UvcFrameMutex;
std::thread g_UvcThread;
std::atomic<bool> g_UvcRunning{ false };
int32_t g_UvcWidth = 0;
int32_t g_UvcHeight = 0;
std::vector<uint8_t> g_LatestUvcBgra;
uint64_t g_LatestUvcTs = 0;

HRESULT ConfigureRgb32Output(
    IMFSourceReader* pReader,
    int32_t prefW,
    int32_t prefH,
    int32_t& outW,
    int32_t& outH,
    int32_t& outStride,
    bool& outBottomUp
) {
    IMFMediaType* pType = nullptr;
    HRESULT hr = MFCreateMediaType(&pType);
    if (FAILED(hr)) return hr;

    pType->SetGUID(MF_MT_MAJOR_TYPE, MFMediaType_Video);
    pType->SetGUID(MF_MT_SUBTYPE, MFVideoFormat_RGB32);
    if (prefW > 0 && prefH > 0) {
        MFSetAttributeSize(pType, MF_MT_FRAME_SIZE, static_cast<UINT32>(prefW), static_cast<UINT32>(prefH));
    }
    hr = pReader->SetCurrentMediaType(static_cast<DWORD>(MF_SOURCE_READER_FIRST_VIDEO_STREAM), nullptr, pType);
    if (FAILED(hr) && prefW > 0 && prefH > 0) {
        pType->DeleteItem(MF_MT_FRAME_SIZE);
        hr = pReader->SetCurrentMediaType(static_cast<DWORD>(MF_SOURCE_READER_FIRST_VIDEO_STREAM), nullptr, pType);
    }
    pType->Release();
    if (FAILED(hr)) return hr;

    IMFMediaType* pActual = nullptr;
    hr = pReader->GetCurrentMediaType(static_cast<DWORD>(MF_SOURCE_READER_FIRST_VIDEO_STREAM), &pActual);
    if (FAILED(hr) || !pActual) return FAILED(hr) ? hr : E_FAIL;

    UINT32 w = 0;
    UINT32 h = 0;
    MFGetAttributeSize(pActual, MF_MT_FRAME_SIZE, &w, &h);
    LONG stride = static_cast<LONG>(w * 4);
    UINT32 rawStride = 0;
    if (SUCCEEDED(pActual->GetUINT32(MF_MT_DEFAULT_STRIDE, &rawStride))) {
        stride = static_cast<LONG>(rawStride);
    }
    pActual->Release();

    if (w == 0 || h == 0) return E_FAIL;
    outW = static_cast<int32_t>(w);
    outH = static_cast<int32_t>(h);
    outBottomUp = (stride < 0);
    outStride = static_cast<int32_t>(std::abs(stride));
    return S_OK;
}

void UvcCaptureWorker(int32_t cameraIndex, int32_t prefW, int32_t prefH, std::atomic<int>* initResult) {
    HRESULT hrCom = CoInitializeEx(nullptr, COINIT_MULTITHREADED);

    IMFActivate** ppDevices = nullptr;
    UINT32 count = 0;
    HRESULT hr = EnumVideoCaptureDevices(&ppDevices, &count);
    if (FAILED(hr)) {
        if (SUCCEEDED(hrCom)) CoUninitialize();
        initResult->store(static_cast<int>(hr), std::memory_order_release);
        return;
    }
    if (static_cast<UINT32>(cameraIndex) >= count) {
        FreeActivateList(ppDevices, count);
        if (SUCCEEDED(hrCom)) CoUninitialize();
        initResult->store(-2, std::memory_order_release);
        return;
    }

    IMFMediaSource* pSource = nullptr;
    hr = ppDevices[cameraIndex]->ActivateObject(IID_PPV_ARGS(&pSource));
    FreeActivateList(ppDevices, count);
    if (FAILED(hr) || !pSource) {
        if (SUCCEEDED(hrCom)) CoUninitialize();
        initResult->store(static_cast<int>(FAILED(hr) ? hr : E_FAIL), std::memory_order_release);
        return;
    }

    IMFAttributes* pReaderAttr = nullptr;
    hr = MFCreateAttributes(&pReaderAttr, 2);
    if (SUCCEEDED(hr)) {
        pReaderAttr->SetUINT32(MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, TRUE);
        pReaderAttr->SetUINT32(MF_READWRITE_DISABLE_CONVERTERS, FALSE);
    }

    IMFSourceReader* pReader = nullptr;
    hr = MFCreateSourceReaderFromMediaSource(pSource, pReaderAttr, &pReader);
    if (pReaderAttr) pReaderAttr->Release();
    if (FAILED(hr) || !pReader) {
        pSource->Shutdown();
        pSource->Release();
        if (SUCCEEDED(hrCom)) CoUninitialize();
        initResult->store(static_cast<int>(FAILED(hr) ? hr : E_FAIL), std::memory_order_release);
        return;
    }

    int32_t w = 0, h = 0, stride = 0;
    bool bottomUp = false;
    hr = ConfigureRgb32Output(
        pReader,
        prefW > 0 ? prefW : 640,
        prefH > 0 ? prefH : 480,
        w, h, stride, bottomUp
    );
    if (FAILED(hr)) {
        pReader->Release();
        pSource->Shutdown();
        pSource->Release();
        if (SUCCEEDED(hrCom)) CoUninitialize();
        initResult->store(static_cast<int>(hr), std::memory_order_release);
        return;
    }

    const size_t frameBytes = static_cast<size_t>(w) * static_cast<size_t>(h) * 4;
    std::vector<uint8_t> scratch(frameBytes, 0);
    {
        std::lock_guard<std::mutex> flock(g_UvcFrameMutex);
        g_UvcWidth = w;
        g_UvcHeight = h;
        g_LatestUvcBgra.assign(frameBytes, 0);
        g_LatestUvcTs = 0;
    }

    initResult->store(0, std::memory_order_release);

    while (g_UvcRunning.load(std::memory_order_acquire)) {
        DWORD streamIdx = 0;
        DWORD flags = 0;
        LONGLONG llTime = 0;
        IMFSample* pSample = nullptr;
        hr = pReader->ReadSample(
            static_cast<DWORD>(MF_SOURCE_READER_FIRST_VIDEO_STREAM),
            0, &streamIdx, &flags, &llTime, &pSample
        );
        if (SUCCEEDED(hr) && pSample) {
            IMFMediaBuffer* pBuf = nullptr;
            if (SUCCEEDED(pSample->ConvertToContiguousBuffer(&pBuf)) && pBuf) {
                BYTE* pRaw = nullptr;
                DWORD maxLen = 0, curLen = 0;
                if (SUCCEEDED(pBuf->Lock(&pRaw, &maxLen, &curLen)) && pRaw) {
                    const size_t rowBytes = static_cast<size_t>(w) * 4;
                    if (curLen >= static_cast<DWORD>(h * stride)) {
                        for (int32_t y = 0; y < h; ++y) {
                            const int32_t srcRow = bottomUp ? (h - 1 - y) : y;
                            std::memcpy(
                                scratch.data() + static_cast<size_t>(y) * rowBytes,
                                pRaw + static_cast<size_t>(srcRow) * stride,
                                rowBytes
                            );
                        }
                        for (size_t idx = 3; idx < frameBytes; idx += 4) {
                            scratch[idx] = 255;
                        }
                        std::lock_guard<std::mutex> flock(g_UvcFrameMutex);
                        g_LatestUvcBgra.swap(scratch);
                        if (scratch.size() != frameBytes) scratch.resize(frameBytes);
                        g_LatestUvcTs = QueryMicroseconds();
                    }
                    pBuf->Unlock();
                }
                pBuf->Release();
            }
            pSample->Release();
        } else {
            std::this_thread::sleep_for(std::chrono::milliseconds(8));
        }
    }

    pReader->Release();
    pSource->Shutdown();
    pSource->Release();
    if (SUCCEEDED(hrCom)) CoUninitialize();
}

// ============================================================================
// DYNAMIC ONNX RUNTIME v14 ENGINE STATE
// ============================================================================

struct ManagedOrtSession {
    OrtSession* session = nullptr;
    std::string input_name;
    std::string output_name;
};

std::mutex g_OrtMutex;
HMODULE g_hOrtModule = nullptr;
const OrtApi* g_pOrt = nullptr;
OrtEnv* g_pOrtEnv = nullptr;
OrtMemoryInfo* g_pCpuMemInfo = nullptr;
std::string g_OrtVersionStr = "uninitialized";
std::string g_OrtLastError;
uint64_t g_NextSessionId = 1;
std::unordered_map<uint64_t, std::unique_ptr<ManagedOrtSession>> g_Sessions;

void SetOrtErrorLocked(const char* prefix, OrtStatus* status) {
    if (!status) {
        g_OrtLastError = prefix ? prefix : "";
        return;
    }
    const char* msg = g_pOrt ? g_pOrt->GetErrorMessage(status) : "ORT error";
    g_OrtLastError = std::string(prefix ? prefix : "ORT") + ": " + (msg ? msg : "unknown");
    if (g_pOrt) {
        g_pOrt->ReleaseStatus(status);
    }
}

// ============================================================================
// DEDICATED-THREAD WIN32 WASAPI SPEAKER OUTPUT & 16 KHZ MIC CAPTURE
// ============================================================================

std::mutex g_OutLifecycleMutex;
std::mutex g_OutQueueMutex;
std::deque<int16_t> g_OutPcmQueue;
constexpr size_t MAX_OUT_PCM_SAMPLES = 48000 * 30; // 30s hard cap against unbounded queue growth
std::thread g_OutThread;
std::atomic<bool> g_OutRunning{ false };
std::atomic<bool> g_OutFlushRequested{ false };
std::atomic<int32_t> g_OutSampleRate{ 22050 };
std::atomic<int32_t> g_OutIsPlaying{ 0 };
std::atomic<float> g_OutLiveRms{ 0.0f };

void SpeakerRenderWorker(int32_t sampleRate, std::atomic<int>* initResult) {
    HRESULT hrCom = CoInitializeEx(nullptr, COINIT_MULTITHREADED);

    IMMDeviceEnumerator* pEnum = nullptr;
    IMMDevice* pDevice = nullptr;
    IAudioClient* pClient = nullptr;
    IAudioRenderClient* pRender = nullptr;

    HRESULT hr = CoCreateInstance(
        __uuidof(MMDeviceEnumerator),
        nullptr,
        CLSCTX_ALL,
        __uuidof(IMMDeviceEnumerator),
        reinterpret_cast<void**>(&pEnum)
    );
    if (SUCCEEDED(hr) && pEnum) {
        hr = pEnum->GetDefaultAudioEndpoint(eRender, eConsole, &pDevice);
    }
    if (SUCCEEDED(hr) && pDevice) {
        hr = pDevice->Activate(__uuidof(IAudioClient), CLSCTX_ALL, nullptr, reinterpret_cast<void**>(&pClient));
    }

    WAVEFORMATEX wfx = {};
    wfx.wFormatTag = WAVE_FORMAT_PCM;
    wfx.nChannels = 1;
    wfx.nSamplesPerSec = static_cast<DWORD>(sampleRate);
    wfx.wBitsPerSample = 16;
    wfx.nBlockAlign = 2;
    wfx.nAvgBytesPerSec = wfx.nSamplesPerSec * wfx.nBlockAlign;

    if (SUCCEEDED(hr) && pClient) {
        // 40 ms shared buffer with Windows kernel SRC resampler
        const REFERENCE_TIME hnsBuffer = 40 * 10000;
        hr = pClient->Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
            hnsBuffer,
            0,
            &wfx,
            nullptr
        );
    }
    UINT32 bufferFrameCount = 0;
    if (SUCCEEDED(hr) && pClient) {
        hr = pClient->GetBufferSize(&bufferFrameCount);
    }
    if (SUCCEEDED(hr) && pClient) {
        hr = pClient->GetService(__uuidof(IAudioRenderClient), reinterpret_cast<void**>(&pRender));
    }
    if (SUCCEEDED(hr) && pClient) {
        hr = pClient->Start();
    }

    if (FAILED(hr) || !pClient || !pRender || bufferFrameCount == 0) {
        if (pRender) pRender->Release();
        if (pClient) pClient->Release();
        if (pDevice) pDevice->Release();
        if (pEnum) pEnum->Release();
        if (SUCCEEDED(hrCom)) CoUninitialize();
        initResult->store(static_cast<int>(FAILED(hr) ? hr : E_FAIL));
        return;
    }

    initResult->store(0);

    while (g_OutRunning.load(std::memory_order_relaxed)) {
        if (g_OutFlushRequested.exchange(false, std::memory_order_acq_rel)) {
            {
                std::lock_guard<std::mutex> qlock(g_OutQueueMutex);
                g_OutPcmQueue.clear();
            }
            pClient->Stop();
            pClient->Reset();
            pClient->Start();
            g_OutIsPlaying.store(0, std::memory_order_relaxed);
            g_OutLiveRms.store(0.0f, std::memory_order_relaxed);
        }

        UINT32 padding = 0;
        if (FAILED(pClient->GetCurrentPadding(&padding))) {
            std::this_thread::sleep_for(std::chrono::milliseconds(4));
            continue;
        }
        const UINT32 availFrames = (bufferFrameCount > padding) ? (bufferFrameCount - padding) : 0;
        if (availFrames < 64) {
            std::this_thread::sleep_for(std::chrono::milliseconds(4));
            continue;
        }

        UINT32 framesToWrite = 0;
        double sumSq = 0.0;
        {
            std::lock_guard<std::mutex> qlock(g_OutQueueMutex);
            if (!g_OutPcmQueue.empty()) {
                framesToWrite = std::min(availFrames, static_cast<UINT32>(g_OutPcmQueue.size()));
                BYTE* pData = nullptr;
                if (SUCCEEDED(pRender->GetBuffer(framesToWrite, &pData)) && pData) {
                    auto* dst = reinterpret_cast<int16_t*>(pData);
                    for (UINT32 i = 0; i < framesToWrite; ++i) {
                        const int16_t s = g_OutPcmQueue.front();
                        g_OutPcmQueue.pop_front();
                        dst[i] = s;
                        const double norm = static_cast<double>(s) / 32768.0;
                        sumSq += norm * norm;
                    }
                    pRender->ReleaseBuffer(framesToWrite, 0);
                } else {
                    framesToWrite = 0;
                }
            }
        }

        if (framesToWrite > 0) {
            const float rms = static_cast<float>(std::sqrt(sumSq / framesToWrite));
            g_OutLiveRms.store(rms, std::memory_order_relaxed);
            g_OutIsPlaying.store(1, std::memory_order_relaxed);
        } else {
            g_OutLiveRms.store(g_OutLiveRms.load(std::memory_order_relaxed) * 0.65f, std::memory_order_relaxed);
            g_OutIsPlaying.store((padding > 0) ? 1 : 0, std::memory_order_relaxed);
            std::this_thread::sleep_for(std::chrono::milliseconds(5));
        }
    }

    pClient->Stop();
    pRender->Release();
    pClient->Release();
    pDevice->Release();
    pEnum->Release();
    if (SUCCEEDED(hrCom)) CoUninitialize();
}

std::mutex g_MicLifecycleMutex;
std::mutex g_MicRingMutex;
std::deque<int16_t> g_MicRing;
constexpr size_t MAX_MIC_RING_SAMPLES = 16000 * 6; // 6s ring cap
std::thread g_MicThread;
std::atomic<bool> g_MicRunning{ false };
std::atomic<float> g_MicLiveRms{ 0.0f };
std::string g_ActiveMicNameUtf8;

// PKEY_Device_FriendlyName = {a45c254e-df1c-4efd-8020-67d146a850e0}, 14
const PROPERTYKEY kPkeyDeviceFriendlyName = {
    { 0xa45c254e, 0xdf1c, 0x4efd, { 0x80, 0x20, 0x67, 0xd1, 0x46, 0xa8, 0x50, 0xe0 } },
    14
};

std::string WideToUtf8Str(const wchar_t* wstr) {
    if (!wstr || wstr[0] == L'\0') return {};
    int needed = WideCharToMultiByte(CP_UTF8, 0, wstr, -1, nullptr, 0, nullptr, nullptr);
    if (needed <= 1) return {};
    std::string out(static_cast<size_t>(needed - 1), '\0');
    WideCharToMultiByte(CP_UTF8, 0, wstr, -1, out.data(), needed - 1, nullptr, nullptr);
    return out;
}

std::string GetImmDeviceFriendlyNameUtf8(IMMDevice* pDevice) {
    if (!pDevice) return "Unknown Audio Input";
    IPropertyStore* pProps = nullptr;
    if (FAILED(pDevice->OpenPropertyStore(STGM_READ, &pProps)) || !pProps) {
        return "Audio Capture Endpoint";
    }
    PROPVARIANT varName;
    PropVariantInit(&varName);
    std::string result = "Audio Capture Endpoint";
    if (SUCCEEDED(pProps->GetValue(kPkeyDeviceFriendlyName, &varName))) {
        if (varName.vt == VT_LPWSTR && varName.pwszVal) {
            std::string converted = WideToUtf8Str(varName.pwszVal);
            if (!converted.empty()) {
                result = std::move(converted);
            }
        }
    }
    PropVariantClear(&varName);
    pProps->Release();
    return result;
}

std::string ToLowerAscii(std::string s) {
    for (char& c : s) {
        c = static_cast<char>(std::tolower(static_cast<unsigned char>(c)));
    }
    return s;
}

int PickBestCaptureDeviceIndex(IMMDeviceCollection* pCollection, UINT count) {
    if (!pCollection || count == 0) return -1;
    int bestIdx = -1;
    int bestScore = -9999;
    for (UINT i = 0; i < count; ++i) {
        IMMDevice* pDev = nullptr;
        if (FAILED(pCollection->Item(i, &pDev)) || !pDev) continue;
        const std::string lower = ToLowerAscii(GetImmDeviceFriendlyNameUtf8(pDev));
        pDev->Release();

        int score = 10;
        if (lower.find("stereo mix") != std::string::npos ||
            lower.find("what u hear") != std::string::npos ||
            lower.find("loopback") != std::string::npos) {
            score = -500;
        } else {
            if (lower.find("kinect") != std::string::npos) score += 200;
            if (lower.find("microphone array") != std::string::npos) score += 100;
            if (lower.find("microphone") != std::string::npos || lower.find("headset") != std::string::npos) {
                score += 50;
            }
        }
        if (score > bestScore) {
            bestScore = score;
            bestIdx = static_cast<int>(i);
        }
    }
    return bestIdx;
}

void WasapiMicWorker(int32_t deviceIndex, int32_t sampleRate, std::atomic<int>* initResult) {
    HRESULT hrCom = CoInitializeEx(nullptr, COINIT_MULTITHREADED);

    IMMDeviceEnumerator* pEnum = nullptr;
    IMMDeviceCollection* pCollection = nullptr;
    IMMDevice* pDevice = nullptr;
    IAudioClient* pClient = nullptr;
    IAudioCaptureClient* pCapture = nullptr;

    HRESULT hr = CoCreateInstance(
        __uuidof(MMDeviceEnumerator),
        nullptr,
        CLSCTX_ALL,
        __uuidof(IMMDeviceEnumerator),
        reinterpret_cast<void**>(&pEnum)
    );
    if (SUCCEEDED(hr) && pEnum) {
        if (SUCCEEDED(pEnum->EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE, &pCollection)) && pCollection) {
            UINT count = 0;
            pCollection->GetCount(&count);
            int chosen = deviceIndex;
            if (chosen < 0 || static_cast<UINT>(chosen) >= count) {
                chosen = PickBestCaptureDeviceIndex(pCollection, count);
            }
            if (chosen >= 0 && static_cast<UINT>(chosen) < count) {
                hr = pCollection->Item(static_cast<UINT>(chosen), &pDevice);
            }
            pCollection->Release();
            pCollection = nullptr;
        }
        if (!pDevice) {
            hr = pEnum->GetDefaultAudioEndpoint(eCapture, eCommunications, &pDevice);
            if (FAILED(hr)) {
                hr = pEnum->GetDefaultAudioEndpoint(eCapture, eConsole, &pDevice);
            }
        }
    }
    if (pDevice) {
        std::lock_guard<std::mutex> rlock(g_MicRingMutex);
        g_ActiveMicNameUtf8 = GetImmDeviceFriendlyNameUtf8(pDevice);
    }
    if (SUCCEEDED(hr) && pDevice) {
        hr = pDevice->Activate(__uuidof(IAudioClient), CLSCTX_ALL, nullptr, reinterpret_cast<void**>(&pClient));
    }

    WAVEFORMATEX wfx = {};
    wfx.wFormatTag = WAVE_FORMAT_PCM;
    wfx.nChannels = 1;
    wfx.nSamplesPerSec = static_cast<DWORD>(sampleRate);
    wfx.wBitsPerSample = 16;
    wfx.nBlockAlign = 2;
    wfx.nAvgBytesPerSec = wfx.nSamplesPerSec * wfx.nBlockAlign;

    if (SUCCEEDED(hr) && pClient) {
        const REFERENCE_TIME hnsBuffer = 40 * 10000;
        hr = pClient->Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
            hnsBuffer,
            0,
            &wfx,
            nullptr
        );
    }
    if (SUCCEEDED(hr) && pClient) {
        hr = pClient->GetService(__uuidof(IAudioCaptureClient), reinterpret_cast<void**>(&pCapture));
    }
    if (SUCCEEDED(hr) && pClient) {
        hr = pClient->Start();
    }

    if (FAILED(hr) || !pClient || !pCapture) {
        if (pCapture) pCapture->Release();
        if (pClient) pClient->Release();
        if (pDevice) pDevice->Release();
        if (pEnum) pEnum->Release();
        if (SUCCEEDED(hrCom)) CoUninitialize();
        initResult->store(static_cast<int>(FAILED(hr) ? hr : E_FAIL));
        return;
    }

    initResult->store(0);

    while (g_MicRunning.load(std::memory_order_relaxed)) {
        UINT32 packetLen = 0;
        if (FAILED(pCapture->GetNextPacketSize(&packetLen)) || packetLen == 0) {
            std::this_thread::sleep_for(std::chrono::milliseconds(5));
            continue;
        }
        while (packetLen > 0 && g_MicRunning.load(std::memory_order_relaxed)) {
            BYTE* pData = nullptr;
            UINT32 numFrames = 0;
            DWORD flags = 0;
            if (FAILED(pCapture->GetBuffer(&pData, &numFrames, &flags, nullptr, nullptr))) {
                break;
            }
            if (numFrames > 0) {
                double sumSq = 0.0;
                std::lock_guard<std::mutex> rlock(g_MicRingMutex);
                if (flags & AUDCLNT_BUFFERFLAGS_SILENT || !pData) {
                    for (UINT32 i = 0; i < numFrames; ++i) {
                        g_MicRing.push_back(0);
                    }
                } else {
                    const auto* src = reinterpret_cast<const int16_t*>(pData);
                    for (UINT32 i = 0; i < numFrames; ++i) {
                        g_MicRing.push_back(src[i]);
                        const double n = static_cast<double>(src[i]) / 32768.0;
                        sumSq += n * n;
                    }
                }
                while (g_MicRing.size() > MAX_MIC_RING_SAMPLES) {
                    g_MicRing.pop_front();
                }
                g_MicLiveRms.store(static_cast<float>(std::sqrt(sumSq / numFrames)), std::memory_order_relaxed);
            }
            pCapture->ReleaseBuffer(numFrames);
            if (FAILED(pCapture->GetNextPacketSize(&packetLen))) {
                break;
            }
        }
    }

    pClient->Stop();
    pCapture->Release();
    pClient->Release();
    pDevice->Release();
    pEnum->Release();
    if (SUCCEEDED(hrCom)) CoUninitialize();
}

} // namespace

// ============================================================================
// 1. UNIVERSAL UVC RGB CAMERA EXPORTS (STA-SAFE)
// ============================================================================

extern "C" ICMO_API int UvcGetCameraCount(int32_t* outCount) {
    if (!outCount) return -1;
    ScopedComApartment com;
    IMFActivate** ppDevices = nullptr;
    UINT32 count = 0;
    HRESULT hr = EnumVideoCaptureDevices(&ppDevices, &count);
    if (FAILED(hr)) {
        *outCount = 0;
        return static_cast<int>(hr);
    }
    *outCount = static_cast<int32_t>(count);
    FreeActivateList(ppDevices, count);
    return 0;
}

extern "C" ICMO_API int UvcGetCameraNameUtf8(int32_t cameraIndex, char* outNameUtf8, int32_t maxBytes) {
    if (!outNameUtf8 || maxBytes <= 1 || cameraIndex < 0) return -1;
    outNameUtf8[0] = '\0';
    ScopedComApartment com;

    IMFActivate** ppDevices = nullptr;
    UINT32 count = 0;
    HRESULT hr = EnumVideoCaptureDevices(&ppDevices, &count);
    if (FAILED(hr)) return static_cast<int>(hr);

    if (static_cast<UINT32>(cameraIndex) >= count) {
        FreeActivateList(ppDevices, count);
        return -2;
    }

    WCHAR* pszFriendly = nullptr;
    UINT32 cch = 0;
    hr = ppDevices[cameraIndex]->GetAllocatedString(MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME, &pszFriendly, &cch);
    int written = 0;
    if (SUCCEEDED(hr) && pszFriendly) {
        written = WideCharToMultiByte(CP_UTF8, 0, pszFriendly, -1, outNameUtf8, maxBytes, nullptr, nullptr);
        CoTaskMemFree(pszFriendly);
    }
    FreeActivateList(ppDevices, count);
    return (written > 0) ? 0 : -3;
}

extern "C" ICMO_API void UvcCloseCamera(void) {
    std::lock_guard<std::mutex> lock(g_UvcLifecycleMutex);
    g_UvcRunning.store(false, std::memory_order_release);
    if (g_UvcThread.joinable()) {
        g_UvcThread.join();
    }
    std::lock_guard<std::mutex> flock(g_UvcFrameMutex);
    g_UvcWidth = 0;
    g_UvcHeight = 0;
    g_LatestUvcBgra.clear();
    g_LatestUvcTs = 0;
}

extern "C" ICMO_API int UvcIsCameraOpen(void) {
    return g_UvcRunning.load(std::memory_order_acquire) ? 1 : 0;
}

extern "C" ICMO_API int UvcOpenCamera(int32_t cameraIndex, int32_t preferredWidth, int32_t preferredHeight) {
    if (cameraIndex < 0) return -1;
    std::lock_guard<std::mutex> lock(g_UvcLifecycleMutex);
    g_UvcRunning.store(false, std::memory_order_release);
    if (g_UvcThread.joinable()) {
        g_UvcThread.join();
    }
    {
        std::lock_guard<std::mutex> flock(g_UvcFrameMutex);
        g_UvcWidth = 0;
        g_UvcHeight = 0;
        g_LatestUvcBgra.clear();
        g_LatestUvcTs = 0;
    }

    g_UvcRunning.store(true, std::memory_order_release);
    std::atomic<int> initState{ 999 };
    g_UvcThread = std::thread(UvcCaptureWorker, cameraIndex, preferredWidth, preferredHeight, &initState);
    while (initState.load(std::memory_order_acquire) == 999) {
        std::this_thread::sleep_for(std::chrono::milliseconds(1));
    }
    const int rc = initState.load(std::memory_order_acquire);
    if (rc != 0) {
        g_UvcRunning.store(false, std::memory_order_release);
        if (g_UvcThread.joinable()) g_UvcThread.join();
    }
    return rc;
}

extern "C" ICMO_API int UvcPollFrameBGRA(
    uint8_t* outBgra,
    int32_t maxBytes,
    int32_t* outWidth,
    int32_t* outHeight,
    uint64_t* outTimestampUs
) {
    if (!outBgra || maxBytes <= 0) return -1;
    if (!g_UvcRunning.load(std::memory_order_acquire)) return -2;

    std::lock_guard<std::mutex> flock(g_UvcFrameMutex);
    if (g_UvcWidth <= 0 || g_UvcHeight <= 0) return -2;
    if (g_LatestUvcTs == 0) return 0;

    const size_t frameBytes = static_cast<size_t>(g_UvcWidth) * static_cast<size_t>(g_UvcHeight) * 4;
    if (static_cast<size_t>(maxBytes) < frameBytes || g_LatestUvcBgra.size() < frameBytes) return -3;

    std::memcpy(outBgra, g_LatestUvcBgra.data(), frameBytes);
    if (outWidth) *outWidth = g_UvcWidth;
    if (outHeight) *outHeight = g_UvcHeight;
    if (outTimestampUs) *outTimestampUs = g_LatestUvcTs;
    return static_cast<int>(frameBytes);
}

extern "C" ICMO_API int UvcAnalyzeFaceAndBlendshapesBGRA(
    const uint8_t* bgra,
    int32_t width,
    int32_t height,
    int32_t strideBytes,
    UvcRgbAnalysisV1* outAnalysis
) {
    if (!bgra || !outAnalysis || width < 32 || height < 32 || strideBytes < width * 4) return -1;

    std::memset(outAnalysis, 0, sizeof(UvcRgbAnalysisV1));
    outAnalysis->struct_size = sizeof(UvcRgbAnalysisV1);
    outAnalysis->head_pose[5] = 1.0f;

    // Law-8 skin-tone-neutral foreground luminance & structure detector (zero chromatic skin-color bias)
    auto pixelLuma = [&](int x, int y) -> int {
        const uint8_t* p = bgra + static_cast<size_t>(y) * strideBytes + static_cast<size_t>(x) * 4;
        return (299 * p[2] + 587 * p[1] + 114 * p[0]) / 1000;
    };

    double bgSum = 0.0;
    int bgCount = 0;
    for (int x = 0; x < width; x += 4) {
        bgSum += pixelLuma(x, 2) + pixelLuma(x, height - 3);
        bgCount += 2;
    }
    for (int y = 0; y < height; y += 4) {
        bgSum += pixelLuma(2, y) + pixelLuma(width - 3, y);
        bgCount += 2;
    }
    const double bgLuma = (bgCount > 0) ? (bgSum / bgCount) : 128.0;

    double sumX = 0.0;
    double sumY = 0.0;
    int fgCount = 0;
    int minX = width;
    int minY = height;
    int maxX = 0;
    int maxY = 0;

    for (int y = height / 10; y < (height * 9) / 10; y += 4) {
        for (int x = width / 8; x < (width * 7) / 8; x += 4) {
            const int luma = pixelLuma(x, y);
            const int gx = std::abs(pixelLuma(std::min(width - 1, x + 2), y) - pixelLuma(std::max(0, x - 2), y));
            const int gy = std::abs(pixelLuma(x, std::min(height - 1, y + 2)) - pixelLuma(x, std::max(0, y - 2)));
            const double bgDiff = std::abs(static_cast<double>(luma) - bgLuma);

            if (bgDiff >= 22.0 || (gx + gy) >= 18) {
                sumX += x;
                sumY += y;
                ++fgCount;
                minX = std::min(minX, x);
                minY = std::min(minY, y);
                maxX = std::max(maxX, x);
                maxY = std::max(maxY, y);
            }
        }
    }

    int fx = width / 4;
    int fy = height / 6;
    int fw = width / 2;
    int fh = (height * 2) / 3;
    bool detected = false;

    if (fgCount >= 36 && (maxX - minX) >= 32 && (maxY - minY) >= 32) {
        detected = true;
        const double cx = sumX / fgCount;
        const double cy = sumY / fgCount;
        fw = std::clamp(static_cast<int>((maxX - minX) * 1.05), 48, (width * 3) / 4);
        fh = std::clamp(static_cast<int>(fw * 1.22), 56, (height * 4) / 5);
        fx = std::clamp(static_cast<int>(cx - fw * 0.5), 0, width - fw);
        fy = std::clamp(static_cast<int>(cy - fh * 0.48), 0, height - fh);
    }

    outAnalysis->face_detected = detected ? 1 : 0;
    outAnalysis->face_bbox[0] = fx;
    outAnalysis->face_bbox[1] = fy;
    outAnalysis->face_bbox[2] = fw;
    outAnalysis->face_bbox[3] = fh;

    double lapSum = 0.0;
    double lapSum2 = 0.0;
    int lapCount = 0;
    for (int y = fy + 2; y < fy + fh - 2; y += 2) {
        const uint8_t* prev = bgra + static_cast<size_t>(y - 1) * strideBytes;
        const uint8_t* curr = bgra + static_cast<size_t>(y) * strideBytes;
        const uint8_t* next = bgra + static_cast<size_t>(y + 1) * strideBytes;
        for (int x = fx + 2; x < fx + fw - 2; x += 2) {
            const int c = curr[x * 4 + 1];
            const int lap = 4 * c - prev[x * 4 + 1] - next[x * 4 + 1] - curr[(x - 1) * 4 + 1] - curr[(x + 1) * 4 + 1];
            lapSum += lap;
            lapSum2 += static_cast<double>(lap) * lap;
            ++lapCount;
        }
    }
    float texScore = 0.0f;
    if (lapCount > 16) {
        const double mean = lapSum / lapCount;
        const double var = std::max(0.0, (lapSum2 / lapCount) - mean * mean);
        texScore = Clamp01(static_cast<float>(var / 220.0));
    }
    outAnalysis->texture_liveness = texScore;

    if (!detected) {
        outAnalysis->confidence = 0.15f;
        return 0;
    }

    const float normCx = ((fx + fw * 0.5f) / static_cast<float>(width)) - 0.5f;
    const float normCy = 0.5f - ((fy + fh * 0.5f) / static_cast<float>(height));
    const float yawDeg = std::clamp(normCx * 46.0f, -28.0f, 28.0f);
    const float pitchDeg = std::clamp(normCy * 34.0f, -22.0f, 22.0f);
    const float tzMeters = std::clamp(0.24f * (static_cast<float>(width) / std::max(48.0f, static_cast<float>(fw))), 0.45f, 2.2f);

    auto bandDarkRatio = [&](int rx, int ry, int rw, int rh, int thresholdLuma) -> float {
        rx = std::clamp(rx, 0, width - 2);
        ry = std::clamp(ry, 0, height - 2);
        rw = std::clamp(rw, 2, width - rx);
        rh = std::clamp(rh, 2, height - ry);
        int dark = 0;
        int total = 0;
        for (int y = ry; y < ry + rh; ++y) {
            const uint8_t* rptr = bgra + static_cast<size_t>(y) * strideBytes;
            for (int x = rx; x < rx + rw; ++x) {
                const int luma = (299 * rptr[x * 4 + 2] + 587 * rptr[x * 4 + 1] + 114 * rptr[x * 4 + 0]) / 1000;
                if (luma < thresholdLuma) ++dark;
                ++total;
            }
        }
        return (total > 0) ? (static_cast<float>(dark) / static_cast<float>(total)) : 0.0f;
    };

    long lumaAcc = 0;
    int lumaSamples = 0;
    for (int y = fy + fh / 4; y < fy + (fh * 3) / 4; y += 4) {
        const uint8_t* rptr = bgra + static_cast<size_t>(y) * strideBytes;
        for (int x = fx + fw / 4; x < fx + (fw * 3) / 4; x += 4) {
            lumaAcc += (299 * rptr[x * 4 + 2] + 587 * rptr[x * 4 + 1] + 114 * rptr[x * 4 + 0]) / 1000;
            ++lumaSamples;
        }
    }
    const int meanFaceLuma = (lumaSamples > 0) ? static_cast<int>(lumaAcc / lumaSamples) : 120;
    const int cavityThresh = std::max(25, (meanFaceLuma * 55) / 100);

    const float leftEyeOpen = bandDarkRatio(fx + static_cast<int>(fw * 0.20f), fy + static_cast<int>(fh * 0.32f), std::max(6, fw / 5), std::max(4, fh / 9), cavityThresh);
    const float rightEyeOpen = bandDarkRatio(fx + static_cast<int>(fw * 0.60f), fy + static_cast<int>(fh * 0.32f), std::max(6, fw / 5), std::max(4, fh / 9), cavityThresh);
    const float mouthDark = bandDarkRatio(fx + static_cast<int>(fw * 0.30f), fy + static_cast<int>(fh * 0.68f), std::max(8, (fw * 2) / 5), std::max(6, fh / 6), cavityThresh);
    const float browDark = bandDarkRatio(fx + static_cast<int>(fw * 0.22f), fy + static_cast<int>(fh * 0.22f), std::max(8, (fw * 3) / 5), std::max(4, fh / 11), (meanFaceLuma * 70) / 100);

    const float blinkL = Clamp01(1.0f - (leftEyeOpen / 0.14f));
    const float blinkR = Clamp01(1.0f - (rightEyeOpen / 0.14f));
    const float jawOpen = Clamp01((mouthDark - 0.04f) * 3.2f);
    const float browRaise = Clamp01((0.18f - browDark) * 2.5f);

    outAnalysis->head_pose[0] = pitchDeg;
    outAnalysis->head_pose[1] = yawDeg;
    outAnalysis->head_pose[2] = 0.0f;
    outAnalysis->head_pose[3] = normCx * 0.35f;
    outAnalysis->head_pose[4] = normCy * 0.25f;
    outAnalysis->head_pose[5] = tzMeters;

    outAnalysis->arkit_52[BS_EYE_BLINK_L] = blinkL;
    outAnalysis->arkit_52[BS_EYE_BLINK_R] = blinkR;
    outAnalysis->arkit_52[BS_JAW_OPEN] = jawOpen;
    outAnalysis->arkit_52[BS_MOUTH_LOWER_DOWN_L] = jawOpen * 0.6f;
    outAnalysis->arkit_52[BS_MOUTH_LOWER_DOWN_R] = jawOpen * 0.6f;
    outAnalysis->arkit_52[BS_MOUTH_CLOSE] = (jawOpen < 0.04f) ? 0.15f : 0.0f;
    outAnalysis->arkit_52[BS_BROW_INNER_UP] = browRaise;
    outAnalysis->arkit_52[BS_BROW_OUTER_UP_L] = browRaise * 0.7f;
    outAnalysis->arkit_52[BS_BROW_OUTER_UP_R] = browRaise * 0.7f;
    outAnalysis->arkit_52[BS_BROW_DOWN_L] = 0.0f;
    outAnalysis->arkit_52[BS_BROW_DOWN_R] = 0.0f;
    outAnalysis->arkit_52[BS_MOUTH_SMILE_L] = 0.08f;
    outAnalysis->arkit_52[BS_MOUTH_SMILE_R] = 0.08f;
    outAnalysis->arkit_52[BS_MOUTH_FROWN_L] = 0.0f;
    outAnalysis->arkit_52[BS_MOUTH_FROWN_R] = 0.0f;
    outAnalysis->arkit_52[BS_MOUTH_FUNNEL] = jawOpen * 0.2f;
    outAnalysis->arkit_52[BS_MOUTH_PUCKER] = 0.0f;

    outAnalysis->confidence = 0.82f;
    return 0;
}

// ============================================================================
// 2. DYNAMIC ONNX RUNTIME v14 CPU SESSION EXPORTS (0 MiB VRAM)
// ============================================================================

extern "C" ICMO_API int OrtBridgeInit(const wchar_t* pszOrtDllPath) {
    std::lock_guard<std::mutex> lock(g_OrtMutex);
    if (g_pOrt && g_pOrtEnv && g_pCpuMemInfo) return 1;
    if (!pszOrtDllPath || pszOrtDllPath[0] == L'\0') {
        g_OrtLastError = "Empty onnxruntime.dll path";
        return -1;
    }

    // Avoid mutating process-global DLL search directory; load relative dependencies strictly from ORT DLL dir
    g_hOrtModule = LoadLibraryExW(
        pszOrtDllPath,
        nullptr,
        LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS
    );
    if (!g_hOrtModule) {
        g_hOrtModule = LoadLibraryW(pszOrtDllPath);
    }
    if (!g_hOrtModule) {
        g_OrtLastError = "LoadLibraryExW failed for onnxruntime.dll";
        return -2;
    }

    using FnOrtGetApiBase = const OrtApiBase* (ORT_API_CALL*)(void);
    auto fnBase = reinterpret_cast<FnOrtGetApiBase>(GetProcAddress(g_hOrtModule, "OrtGetApiBase"));
    if (!fnBase) {
        g_OrtLastError = "OrtGetApiBase export missing in onnxruntime.dll";
        FreeLibrary(g_hOrtModule);
        g_hOrtModule = nullptr;
        return -3;
    }

    const OrtApiBase* base = fnBase();
    if (!base) {
        g_OrtLastError = "OrtGetApiBase returned NULL";
        FreeLibrary(g_hOrtModule);
        g_hOrtModule = nullptr;
        return -4;
    }

    const char* ver = base->GetVersionString();
    g_OrtVersionStr = ver ? ver : "1.14+";
    g_pOrt = base->GetApi(ORT_API_VERSION);
    if (!g_pOrt) {
        g_OrtLastError = "OrtApiBase::GetApi(14) returned NULL";
        FreeLibrary(g_hOrtModule);
        g_hOrtModule = nullptr;
        return -5;
    }

    OrtStatus* st = g_pOrt->CreateEnv(ORT_LOGGING_LEVEL_WARNING, "ImpressionCoreNative", &g_pOrtEnv);
    if (st) {
        SetOrtErrorLocked("CreateEnv", st);
        return -6;
    }

    st = g_pOrt->CreateCpuMemoryInfo(OrtArenaAllocator, OrtMemTypeDefault, &g_pCpuMemInfo);
    if (st) {
        SetOrtErrorLocked("CreateCpuMemoryInfo", st);
        return -7;
    }

    g_OrtLastError.clear();
    return 0;
}

extern "C" ICMO_API const char* OrtBridgeGetVersion(void) {
    thread_local std::string t_VersionCopy;
    {
        std::lock_guard<std::mutex> lock(g_OrtMutex);
        t_VersionCopy = g_OrtVersionStr;
    }
    return t_VersionCopy.c_str();
}

extern "C" ICMO_API const char* OrtBridgeGetLastError(void) {
    thread_local std::string t_ErrorCopy;
    {
        std::lock_guard<std::mutex> lock(g_OrtMutex);
        t_ErrorCopy = g_OrtLastError;
    }
    return t_ErrorCopy.c_str();
}

extern "C" ICMO_API int OrtBridgeCreateSession(
    const wchar_t* pszModelPath,
    int32_t intraOpThreads,
    uint64_t* outSessionHandle
) {
    if (!pszModelPath || !outSessionHandle) return -1;
    std::lock_guard<std::mutex> lock(g_OrtMutex);
    *outSessionHandle = 0;
    if (!g_pOrt || !g_pOrtEnv) {
        g_OrtLastError = "OrtBridgeInit must be called first";
        return -2;
    }

    OrtSessionOptions* opts = nullptr;
    OrtStatus* st = g_pOrt->CreateSessionOptions(&opts);
    if (st) {
        SetOrtErrorLocked("CreateSessionOptions", st);
        return -3;
    }
    g_pOrt->SetIntraOpNumThreads(opts, std::clamp(intraOpThreads, 1, 4));
    g_pOrt->SetInterOpNumThreads(opts, 1);
    g_pOrt->SetSessionGraphOptimizationLevel(opts, ORT_ENABLE_ALL);

    OrtSession* session = nullptr;
    st = g_pOrt->CreateSession(g_pOrtEnv, pszModelPath, opts, &session);
    g_pOrt->ReleaseSessionOptions(opts);
    if (st || !session) {
        SetOrtErrorLocked("CreateSession", st);
        return -4;
    }

    OrtAllocator* alloc = nullptr;
    st = g_pOrt->GetAllocatorWithDefaultOptions(&alloc);
    if (st || !alloc) {
        g_pOrt->ReleaseSession(session);
        SetOrtErrorLocked("GetAllocatorWithDefaultOptions", st);
        return -5;
    }

    char* inNameRaw = nullptr;
    st = g_pOrt->SessionGetInputName(session, 0, alloc, &inNameRaw);
    if (st || !inNameRaw) {
        g_pOrt->ReleaseSession(session);
        SetOrtErrorLocked("SessionGetInputName", st);
        return -6;
    }
    std::string inName(inNameRaw);
    alloc->Free(alloc, inNameRaw);

    char* outNameRaw = nullptr;
    st = g_pOrt->SessionGetOutputName(session, 0, alloc, &outNameRaw);
    if (st || !outNameRaw) {
        g_pOrt->ReleaseSession(session);
        SetOrtErrorLocked("SessionGetOutputName", st);
        return -7;
    }
    std::string outName(outNameRaw);
    alloc->Free(alloc, outNameRaw);

    auto managed = std::make_unique<ManagedOrtSession>();
    managed->session = session;
    managed->input_name = std::move(inName);
    managed->output_name = std::move(outName);

    const uint64_t handle = g_NextSessionId++;
    g_Sessions.emplace(handle, std::move(managed));
    *outSessionHandle = handle;
    return 0;
}

extern "C" ICMO_API void OrtBridgeDestroySession(uint64_t sessionHandle) {
    std::lock_guard<std::mutex> lock(g_OrtMutex);
    auto it = g_Sessions.find(sessionHandle);
    if (it != g_Sessions.end()) {
        if (it->second && it->second->session && g_pOrt) {
            g_pOrt->ReleaseSession(it->second->session);
        }
        g_Sessions.erase(it);
    }
}

extern "C" ICMO_API int OrtBridgeRunFloat32(
    uint64_t sessionHandle,
    const float* inputData,
    int64_t inputElementCount,
    const int64_t* inputShape,
    int32_t inputRank,
    float* outputData,
    int64_t maxOutputElements,
    int64_t* outActualElements
) {
    if (!inputData || !inputShape || inputRank <= 0 || inputRank > 8 || inputElementCount <= 0 || !outputData || maxOutputElements <= 0) {
        return -1;
    }
    // Validate inputShape dimensions multiply cleanly to inputElementCount (prevent OOB tensor read)
    int64_t expectedInputElems = 1;
    for (int32_t d = 0; d < inputRank; ++d) {
        if (inputShape[d] <= 0 || inputShape[d] > (INT64_MAX / expectedInputElems)) {
            return -1;
        }
        expectedInputElems *= inputShape[d];
    }
    if (expectedInputElems != inputElementCount) {
        return -1;
    }
    std::lock_guard<std::mutex> lock(g_OrtMutex);
    if (!g_pOrt || !g_pCpuMemInfo) return -2;

    auto it = g_Sessions.find(sessionHandle);
    if (it == g_Sessions.end() || !it->second || !it->second->session) {
        g_OrtLastError = "Invalid ORT session handle";
        return -3;
    }
    ManagedOrtSession* ms = it->second.get();

    OrtValue* inputTensor = nullptr;
    OrtStatus* st = g_pOrt->CreateTensorWithDataAsOrtValue(
        g_pCpuMemInfo,
        const_cast<float*>(inputData),
        static_cast<size_t>(inputElementCount) * sizeof(float),
        inputShape,
        static_cast<size_t>(inputRank),
        ONNX_TENSOR_ELEMENT_DATA_TYPE_FLOAT,
        &inputTensor
    );
    if (st || !inputTensor) {
        SetOrtErrorLocked("CreateTensorWithDataAsOrtValue", st);
        return -4;
    }

    const char* inNames[1] = { ms->input_name.c_str() };
    const char* outNames[1] = { ms->output_name.c_str() };
    OrtValue* outputTensor = nullptr;

    st = g_pOrt->Run(ms->session, nullptr, inNames, &inputTensor, 1, outNames, 1, &outputTensor);
    g_pOrt->ReleaseValue(inputTensor);
    if (st || !outputTensor) {
        SetOrtErrorLocked("OrtApi::Run", st);
        return -5;
    }

    OrtTensorTypeAndShapeInfo* shapeInfo = nullptr;
    st = g_pOrt->GetTensorTypeAndShape(outputTensor, &shapeInfo);
    if (st || !shapeInfo) {
        g_pOrt->ReleaseValue(outputTensor);
        SetOrtErrorLocked("GetTensorTypeAndShape", st);
        return -6;
    }

    ONNXTensorElementDataType outElemType = ONNX_TENSOR_ELEMENT_DATA_TYPE_UNDEFINED;
    st = g_pOrt->GetTensorElementType(shapeInfo, &outElemType);
    if (st || outElemType != ONNX_TENSOR_ELEMENT_DATA_TYPE_FLOAT) {
        g_pOrt->ReleaseTensorTypeAndShapeInfo(shapeInfo);
        g_pOrt->ReleaseValue(outputTensor);
        SetOrtErrorLocked("Output tensor element type is not float32", st);
        return -10;
    }

    size_t elemCount = 0;
    st = g_pOrt->GetTensorShapeElementCount(shapeInfo, &elemCount);
    g_pOrt->ReleaseTensorTypeAndShapeInfo(shapeInfo);
    if (st) {
        g_pOrt->ReleaseValue(outputTensor);
        SetOrtErrorLocked("GetTensorShapeElementCount", st);
        return -7;
    }

    if (outActualElements) {
        *outActualElements = static_cast<int64_t>(elemCount);
    }
    if (static_cast<int64_t>(elemCount) > maxOutputElements) {
        g_pOrt->ReleaseValue(outputTensor);
        g_OrtLastError = "Output buffer too small for ONNX tensor";
        return -8;
    }

    float* rawOut = nullptr;
    st = g_pOrt->GetTensorMutableData(outputTensor, reinterpret_cast<void**>(&rawOut));
    if (st || !rawOut) {
        g_pOrt->ReleaseValue(outputTensor);
        SetOrtErrorLocked("GetTensorMutableData", st);
        return -9;
    }

    std::memcpy(outputData, rawOut, elemCount * sizeof(float));
    g_pOrt->ReleaseValue(outputTensor);
    return 0;
}

// ============================================================================
// 3. DEDICATED-THREAD WIN32 WASAPI SPEAKER & MICROPHONE EXPORTS
// ============================================================================

extern "C" ICMO_API void AudioOutClose(void) {
    std::lock_guard<std::mutex> lock(g_OutLifecycleMutex);
    g_OutRunning.store(false, std::memory_order_release);
    if (g_OutThread.joinable()) {
        g_OutThread.join();
    }
    std::lock_guard<std::mutex> qlock(g_OutQueueMutex);
    g_OutPcmQueue.clear();
    g_OutIsPlaying.store(0, std::memory_order_relaxed);
    g_OutLiveRms.store(0.0f, std::memory_order_relaxed);
}

extern "C" ICMO_API int AudioOutOpen(int32_t sampleRateHz) {
    if (sampleRateHz < 8000 || sampleRateHz > 96000) return -1;
    std::lock_guard<std::mutex> lock(g_OutLifecycleMutex);
    if (g_OutRunning.load(std::memory_order_acquire) && g_OutSampleRate.load() == sampleRateHz) {
        return 0;
    }
    g_OutRunning.store(false, std::memory_order_release);
    if (g_OutThread.joinable()) {
        g_OutThread.join();
    }
    {
        std::lock_guard<std::mutex> qlock(g_OutQueueMutex);
        g_OutPcmQueue.clear();
    }

    g_OutSampleRate.store(sampleRateHz, std::memory_order_relaxed);
    g_OutFlushRequested.store(false, std::memory_order_relaxed);
    g_OutRunning.store(true, std::memory_order_release);

    std::atomic<int> initState{ 999 };
    g_OutThread = std::thread(SpeakerRenderWorker, sampleRateHz, &initState);
    while (initState.load(std::memory_order_acquire) == 999) {
        std::this_thread::sleep_for(std::chrono::milliseconds(1));
    }
    const int rc = initState.load();
    if (rc != 0) {
        g_OutRunning.store(false, std::memory_order_release);
        if (g_OutThread.joinable()) g_OutThread.join();
    }
    return rc;
}

extern "C" ICMO_API int AudioOutQueuePcm16(const int16_t* samples, int32_t sampleCount) {
    if (!samples || sampleCount <= 0) return -1;
    if (!g_OutRunning.load(std::memory_order_acquire)) {
        const int rc = AudioOutOpen(g_OutSampleRate.load());
        if (rc != 0) return rc;
    }
    std::lock_guard<std::mutex> qlock(g_OutQueueMutex);
    const size_t incoming = static_cast<size_t>(sampleCount);
    if (incoming >= MAX_OUT_PCM_SAMPLES) {
        g_OutPcmQueue.assign(samples + (incoming - MAX_OUT_PCM_SAMPLES), samples + incoming);
    } else {
        while (g_OutPcmQueue.size() + incoming > MAX_OUT_PCM_SAMPLES) {
            g_OutPcmQueue.pop_front();
        }
        g_OutPcmQueue.insert(g_OutPcmQueue.end(), samples, samples + sampleCount);
    }
    return sampleCount;
}

extern "C" ICMO_API void AudioOutFlushBargeIn(void) {
    {
        std::lock_guard<std::mutex> qlock(g_OutQueueMutex);
        g_OutPcmQueue.clear();
    }
    g_OutFlushRequested.store(true, std::memory_order_release);
    g_OutIsPlaying.store(0, std::memory_order_relaxed);
    g_OutLiveRms.store(0.0f, std::memory_order_relaxed);
}

extern "C" ICMO_API int AudioOutGetStatus(int32_t* outIsPlaying, int32_t* outQueuedMs, float* outSpeakerRms) {
    size_t qSamples = 0;
    {
        std::lock_guard<std::mutex> qlock(g_OutQueueMutex);
        qSamples = g_OutPcmQueue.size();
    }
    const int32_t sr = std::max(8000, g_OutSampleRate.load());
    const int32_t qMs = static_cast<int32_t>((qSamples * 1000ULL) / static_cast<size_t>(sr));
    const int32_t playing = (qSamples > 0 || g_OutIsPlaying.load(std::memory_order_relaxed) != 0) ? 1 : 0;

    if (outIsPlaying) *outIsPlaying = playing;
    if (outQueuedMs) *outQueuedMs = qMs;
    if (outSpeakerRms) *outSpeakerRms = g_OutLiveRms.load(std::memory_order_relaxed);
    return 0;
}

extern "C" ICMO_API int WasapiMicGetCount(int32_t* outCount) {
    if (!outCount) return -1;
    *outCount = 0;
    ScopedComApartment com;
    IMMDeviceEnumerator* pEnum = nullptr;
    HRESULT hr = CoCreateInstance(
        __uuidof(MMDeviceEnumerator),
        nullptr,
        CLSCTX_ALL,
        __uuidof(IMMDeviceEnumerator),
        reinterpret_cast<void**>(&pEnum)
    );
    if (FAILED(hr) || !pEnum) return static_cast<int>(hr);

    IMMDeviceCollection* pCol = nullptr;
    hr = pEnum->EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE, &pCol);
    if (SUCCEEDED(hr) && pCol) {
        UINT c = 0;
        if (SUCCEEDED(pCol->GetCount(&c))) {
            *outCount = static_cast<int32_t>(c);
        }
        pCol->Release();
    }
    pEnum->Release();
    return 0;
}

extern "C" ICMO_API int WasapiMicGetNameUtf8(int32_t deviceIndex, char* outNameUtf8, int32_t maxBytes) {
    if (!outNameUtf8 || maxBytes <= 1 || deviceIndex < 0) return -1;
    outNameUtf8[0] = '\0';
    ScopedComApartment com;

    IMMDeviceEnumerator* pEnum = nullptr;
    HRESULT hr = CoCreateInstance(
        __uuidof(MMDeviceEnumerator),
        nullptr,
        CLSCTX_ALL,
        __uuidof(IMMDeviceEnumerator),
        reinterpret_cast<void**>(&pEnum)
    );
    if (FAILED(hr) || !pEnum) return static_cast<int>(hr);

    IMMDeviceCollection* pCol = nullptr;
    hr = pEnum->EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE, &pCol);
    if (SUCCEEDED(hr) && pCol) {
        UINT c = 0;
        pCol->GetCount(&c);
        if (static_cast<UINT>(deviceIndex) < c) {
            IMMDevice* pDev = nullptr;
            if (SUCCEEDED(pCol->Item(static_cast<UINT>(deviceIndex), &pDev)) && pDev) {
                std::string name = GetImmDeviceFriendlyNameUtf8(pDev);
                const size_t copyLen = std::min(name.size(), static_cast<size_t>(maxBytes - 1));
                std::memcpy(outNameUtf8, name.data(), copyLen);
                outNameUtf8[copyLen] = '\0';
                pDev->Release();
                pCol->Release();
                pEnum->Release();
                return 0;
            }
        }
        pCol->Release();
    }
    pEnum->Release();
    return -2;
}

extern "C" ICMO_API int WasapiMicGetActiveNameUtf8(char* outNameUtf8, int32_t maxBytes) {
    if (!outNameUtf8 || maxBytes <= 1) return -1;
    std::lock_guard<std::mutex> rlock(g_MicRingMutex);
    const size_t copyLen = std::min(g_ActiveMicNameUtf8.size(), static_cast<size_t>(maxBytes - 1));
    if (copyLen > 0) {
        std::memcpy(outNameUtf8, g_ActiveMicNameUtf8.data(), copyLen);
    }
    outNameUtf8[copyLen] = '\0';
    return 0;
}

extern "C" ICMO_API void WasapiMicClose(void) {
    std::lock_guard<std::mutex> lock(g_MicLifecycleMutex);
    g_MicRunning.store(false, std::memory_order_release);
    if (g_MicThread.joinable()) {
        g_MicThread.join();
    }
    std::lock_guard<std::mutex> rlock(g_MicRingMutex);
    g_MicRing.clear();
    g_ActiveMicNameUtf8.clear();
    g_MicLiveRms.store(0.0f, std::memory_order_relaxed);
}

extern "C" ICMO_API int WasapiMicOpenDevice(int32_t deviceIndex, int32_t sampleRateHz) {
    const int32_t sr = (sampleRateHz > 0) ? sampleRateHz : 16000;
    std::lock_guard<std::mutex> lock(g_MicLifecycleMutex);
    if (g_MicRunning.load(std::memory_order_acquire)) {
        g_MicRunning.store(false, std::memory_order_release);
        if (g_MicThread.joinable()) {
            g_MicThread.join();
        }
    }

    {
        std::lock_guard<std::mutex> rlock(g_MicRingMutex);
        g_MicRing.clear();
        g_ActiveMicNameUtf8.clear();
    }
    g_MicRunning.store(true, std::memory_order_release);
    std::atomic<int> initState{ 999 };
    g_MicThread = std::thread(WasapiMicWorker, deviceIndex, sr, &initState);
    while (initState.load(std::memory_order_acquire) == 999) {
        std::this_thread::sleep_for(std::chrono::milliseconds(1));
    }
    const int rc = initState.load();
    if (rc != 0) {
        g_MicRunning.store(false, std::memory_order_release);
        if (g_MicThread.joinable()) g_MicThread.join();
    }
    return rc;
}

extern "C" ICMO_API int WasapiMicOpen(int32_t sampleRateHz) {
    return WasapiMicOpenDevice(-1, sampleRateHz);
}

extern "C" ICMO_API int WasapiMicReadPcm16(int16_t* outSamples, int32_t maxSamples, float* outMicRms) {
    if (!outSamples || maxSamples <= 0) return -1;
    if (!g_MicRunning.load(std::memory_order_acquire)) return -2;

    std::lock_guard<std::mutex> rlock(g_MicRingMutex);
    const size_t n = std::min(g_MicRing.size(), static_cast<size_t>(maxSamples));
    for (size_t i = 0; i < n; ++i) {
        outSamples[i] = g_MicRing.front();
        g_MicRing.pop_front();
    }
    if (outMicRms) *outMicRms = g_MicLiveRms.load(std::memory_order_relaxed);
    return static_cast<int>(n);
}
