import React, { useEffect, useRef, useState } from 'react';
import axios from 'axios';
import { X, ShieldCheck, Mic, Square, Trash2, CheckCircle2, Cloud, Camera } from 'lucide-react';

const VOICE_CALIBRATION_PROMPTS = [
    'ImpressionCore sovereign virtual identity and acoustic calibration sample.',
    'The quick onyx goblin jumps over the lazy dwarf before twilight.',
    'Spatial microphone arrays isolate the primary speaker in noisy rooms.',
    'Verify my official digital identity against encrypted depth measurements.',
    'Five crisp blue jars hold fresh quartz, amber, and volcanic obsidian.',
    'Full duplex speech synthesis enables immediate natural interruptions.',
    'Check every sensor channel before activating the autonomous avatar.',
    'Bright morning sunlight reflects off calm mountain harbor water.',
    'Please schedule tomorrow morning engineering review for nine thirty.',
    'Smooth vestibulo-ocular tracking preserves natural conversational eye contact.',
    'All telemetry streams remain local, encrypted, and bounded by hardware policy.',
    'Complex neural weights run quantized inside four gigabytes of memory.',
    'Zero cloud transmission keeps personal voiceprints private on this machine.',
    'Switch seamlessly between stylized geometry and photorealistic likeness.',
    'Clear diction helps acoustic encoders measure pitch and formant structure.',
    'Calibrate left and right channel alignment toward zero degrees azimuth.',
    'Always honor explicit operator consent before enabling camera sensors.',
    'Structured reasoning tools return deterministic results without side effects.',
    'Every frame renders smoothly at sixty hertz with blink and gaze micro-motion.',
    'Final calibration sample complete; ready for sovereign voice synthesis.',
];

function encodeInt16ToBase64(int16Array) {
    const bytes = new Uint8Array(int16Array.buffer, int16Array.byteOffset, int16Array.byteLength);
    let binary = '';
    const chunkSize = 0x8000;
    for (let i = 0; i < bytes.length; i += chunkSize) {
        const slice = bytes.subarray(i, i + chunkSize);
        binary += String.fromCharCode(...slice);
    }
    return btoa(binary);
}

function downsampleToInt16(floatSamples, inputRate, targetRate = 16000) {
    if (inputRate === targetRate) {
        const out = new Int16Array(floatSamples.length);
        for (let i = 0; i < floatSamples.length; i += 1) {
            const clamped = Math.max(-1, Math.min(1, floatSamples[i]));
            out[i] = clamped < 0 ? clamped * 0x8000 : clamped * 0x7fff;
        }
        return out;
    }
    const ratio = inputRate / targetRate;
    const newLength = Math.max(1, Math.round(floatSamples.length / ratio));
    const out = new Int16Array(newLength);
    let outIdx = 0;
    let inIdx = 0;
    while (outIdx < newLength) {
        const nextIdx = Math.min(floatSamples.length, Math.round((outIdx + 1) * ratio));
        let sum = 0;
        let count = 0;
        for (let i = inIdx; i < nextIdx; i += 1) {
            sum += floatSamples[i];
            count += 1;
        }
        const sample = count > 0 ? sum / count : 0;
        const clamped = Math.max(-1, Math.min(1, sample));
        out[outIdx] = clamped < 0 ? clamped * 0x8000 : clamped * 0x7fff;
        outIdx += 1;
        inIdx = nextIdx;
    }
    return out;
}

export default function VirtualIdVoiceModal({
    isOpen,
    onClose,
    latestFusionSha256 = null,
    onLog = null,
}) {
    const [activeTab, setActiveTab] = useState('identity');
    const [statusData, setStatusData] = useState(null);
    const [busy, setBusy] = useState(false);
    const [feedback, setFeedback] = useState('');

    // Virtual ID state
    const [subjectName, setSubjectName] = useState('Kirk LaSalle');
    const [useLiveSensor, setUseLiveSensor] = useState(true);
    const [browserImageB64, setBrowserImageB64] = useState('');
    const [challenge, setChallenge] = useState(null);
    const [observedPoses, setObservedPoses] = useState('yaw_left,yaw_right');
    const [activeDid, setActiveDid] = useState('');
    const [enrollResult, setEnrollResult] = useState(null);
    const [verifyResult, setVerifyResult] = useState(null);
    const [manifestResult, setManifestResult] = useState(null);

    // Voice Studio state
    const [speakerName, setSpeakerName] = useState('sovereign_user');
    const [promptIndex, setPromptIndex] = useState(0);
    const [clipTranscript, setClipTranscript] = useState(VOICE_CALIBRATION_PROMPTS[0]);
    const [isRecordingClip, setIsRecordingClip] = useState(false);
    const [clipResult, setClipResult] = useState(null);
    const [gcpProjectId, setGcpProjectId] = useState('impressioncore-gcp');
    const [gcpBucketUri, setGcpBucketUri] = useState('gs://impressioncore-voice-cloning');
    const [gcpGpuType, setGcpGpuType] = useState('nvidia-l4');
    const [gcpPlan, setGcpPlan] = useState(null);
    const [voiceName, setVoiceName] = useState('kirk_piper_v1');
    const [onnxPath, setOnnxPath] = useState('static/voices/en_US-lessac-medium.onnx');
    const [configJsonPath, setConfigJsonPath] = useState('static/voices/en_US-lessac-medium.onnx.json');
    const [voiceActivation, setVoiceActivation] = useState(null);

    // LoRA Studio state
    const [loraStatus, setLoraStatus] = useState(null);
    const [loraCategory, setLoraCategory] = useState('persona');
    const [loraUserPrompt, setLoraUserPrompt] = useState('Greet the user and report system status.');
    const [loraAssistantResponse, setLoraAssistantResponse] = useState(
        'ImpressionCore living avatar online. All local sensors and voice pipelines are ready.',
    );
    const [loraBaseModel, setLoraBaseModel] = useState('Qwen/Qwen3-1.7B');
    const [loraPlan, setLoraPlan] = useState(null);
    const [loraAdapterName, setLoraAdapterName] = useState('kirk_persona_v1');
    const [loraAdapterPath, setLoraAdapterPath] = useState('models/adapters/kirk_persona_v1-q4_k_m.gguf');

    const recorderRef = useRef(null);

    const selectPrompt = (nextIdx) => {
        const clamped = (nextIdx + VOICE_CALIBRATION_PROMPTS.length) % VOICE_CALIBRATION_PROMPTS.length;
        setPromptIndex(clamped);
        setClipTranscript(VOICE_CALIBRATION_PROMPTS[clamped]);
    };

    const refreshStatus = async () => {
        try {
            const [idResp, loraResp] = await Promise.allSettled([
                axios.get('/v1/identity/status'),
                axios.get('/v1/lora/status'),
            ]);
            if (idResp.status === 'fulfilled') {
                setStatusData(idResp.value.data);
                if (!activeDid && Array.isArray(idResp.value.data?.identities) && idResp.value.data.identities.length > 0) {
                    setActiveDid(idResp.value.data.identities[0].did);
                }
            }
            if (loraResp.status === 'fulfilled') {
                setLoraStatus(loraResp.value.data);
            }
        } catch (err) {
            setFeedback(err?.response?.data?.detail || err?.message || 'Failed to load identity status');
        }
    };

    useEffect(() => {
        if (!isOpen) return;
        refreshStatus();
        return () => {
            if (recorderRef.current) {
                const { processor, mute, source, stream, ctx } = recorderRef.current;
                try {
                    processor?.disconnect();
                    mute?.disconnect();
                    source?.disconnect();
                    stream?.getTracks().forEach((t) => t.stop());
                    ctx?.close();
                } catch {
                    // Ignore cleanup errors
                }
                recorderRef.current = null;
            }
        };
    }, [isOpen]);

    if (!isOpen) return null;

    const captureBrowserSnapshot = async () => {
        setBusy(true);
        setFeedback('');
        let stream = null;
        try {
            stream = await navigator.mediaDevices.getUserMedia({ video: { width: 640, height: 480 }, audio: false });
            const video = document.createElement('video');
            video.srcObject = stream;
            video.muted = true;
            await video.play();
            await new Promise((r) => setTimeout(r, 150));
            const canvas = document.createElement('canvas');
            canvas.width = video.videoWidth || 640;
            canvas.height = video.videoHeight || 480;
            canvas.getContext('2d').drawImage(video, 0, 0, canvas.width, canvas.height);
            const dataUrl = canvas.toDataURL('image/jpeg', 0.88);
            setBrowserImageB64(dataUrl);
            setUseLiveSensor(false);
            setFeedback(`Captured browser camera snapshot (${canvas.width}x${canvas.height}).`);
        } catch (err) {
            setFeedback(err?.message || 'Camera capture failed');
        } finally {
            if (stream) {
                stream.getTracks().forEach((t) => t.stop());
            }
            setBusy(false);
        }
    };

    const handleIssueChallenge = async () => {
        setBusy(true);
        setFeedback('');
        try {
            const resp = await axios.post('/v1/identity/challenge', {
                subject_hint: subjectName || 'user',
            });
            setChallenge(resp.data);
            if (Array.isArray(resp.data?.pose_sequence)) {
                setObservedPoses(resp.data.pose_sequence.join(','));
            }
            setFeedback(`Issued liveness challenge ${resp.data.challenge_id}`);
        } catch (err) {
            setFeedback(err?.response?.data?.detail || err?.message || 'Challenge failed');
        } finally {
            setBusy(false);
        }
    };

    const handleEnroll = async () => {
        setBusy(true);
        setFeedback('');
        setVerifyResult(null);
        try {
            const posesList = observedPoses
                .split(',')
                .map((s) => s.trim())
                .filter(Boolean);
            const payload = {
                subject_name: subjectName.trim() || 'Sovereign User',
                use_live_sensor: useLiveSensor,
                image_b64: !useLiveSensor && browserImageB64 ? browserImageB64 : null,
                challenge_id: challenge?.challenge_id || null,
                observed_poses: challenge ? posesList : null,
                spoken_transcript: challenge?.spoken_phrase || null,
                avatar_mesh_sha256: latestFusionSha256 || null,
                liveness_passed: true,
            };
            const resp = await axios.post('/v1/identity/enroll', payload);
            setEnrollResult(resp.data);
            if (resp.data?.did) {
                setActiveDid(resp.data.did);
            }
            setFeedback(`Enrolled Sovereign DID: ${resp.data?.did}`);
            if (onLog) onLog('IDENTITY', `Enrolled Virtual ID ${resp.data?.did}`);
            await refreshStatus();
        } catch (err) {
            setFeedback(err?.response?.data?.detail || err?.message || 'Enrollment failed');
        } finally {
            setBusy(false);
        }
    };

    const handleVerify = async () => {
        if (!activeDid) {
            setFeedback('Select or enroll a DID before verifying.');
            return;
        }
        setBusy(true);
        setFeedback('');
        try {
            const resp = await axios.post('/v1/identity/verify', {
                did: activeDid,
                use_live_sensor: useLiveSensor,
                image_b64: !useLiveSensor && browserImageB64 ? browserImageB64 : null,
                liveness_passed: true,
            });
            setVerifyResult(resp.data);
            setFeedback(
                `Verification ${resp.data.verified ? 'PASSED' : 'FAILED'} (${resp.data.liveness_method})`,
            );
        } catch (err) {
            setFeedback(err?.response?.data?.detail || err?.message || 'Verification failed');
        } finally {
            setBusy(false);
        }
    };

    const handleVerifyManifest = async () => {
        const manifest = enrollResult?.manifest;
        if (!manifest) return;
        setBusy(true);
        try {
            const resp = await axios.post('/v1/identity/manifest/verify', { manifest });
            setManifestResult(resp.data);
        } catch (err) {
            setFeedback(err?.response?.data?.detail || err?.message || 'Manifest check failed');
        } finally {
            setBusy(false);
        }
    };

    const handleRevokeDid = async (did) => {
        setBusy(true);
        try {
            await axios.delete(`/v1/identity/${encodeURIComponent(did)}`);
            if (activeDid === did) setActiveDid('');
            setFeedback(`Revoked identity & erased templates (Law 6): ${did}`);
            await refreshStatus();
        } catch (err) {
            setFeedback(err?.response?.data?.detail || err?.message || 'Revoke failed');
        } finally {
            setBusy(false);
        }
    };

    const toggleRecordClip = async () => {
        setFeedback('');
        if (isRecordingClip && recorderRef.current) {
            const { chunks, sampleRate, processor, mute, source, stream, ctx } = recorderRef.current;
            recorderRef.current = null;
            setIsRecordingClip(false);
            try {
                processor.disconnect();
                mute.disconnect();
                source.disconnect();
                stream.getTracks().forEach((t) => t.stop());
                await ctx.close();
            } catch {
                // Ignore stop errors
            }

            const totalLen = chunks.reduce((acc, arr) => acc + arr.length, 0);
            const merged = new Float32Array(totalLen);
            let offset = 0;
            for (const c of chunks) {
                merged.set(c, offset);
                offset += c.length;
            }
            const pcm16 = downsampleToInt16(merged, sampleRate, 16000);
            const b64 = encodeInt16ToBase64(pcm16);

            setBusy(true);
            try {
                const resp = await axios.post('/v1/voice/dataset/clip', {
                    speaker_name: speakerName.trim() || 'sovereign_user',
                    transcript: clipTranscript.trim() || 'Calibration utterance.',
                    audio_pcm16_b64: b64,
                    sample_rate: 16000,
                });
                setClipResult(resp.data);
                setFeedback(
                    resp.data.accepted
                        ? `Voice clip accepted (total=${resp.data.clip_count}, ${resp.data.total_duration_s}s)`
                        : `Voice clip rejected: ${resp.data.reason || 'quality check'}`,
                );
            } catch (err) {
                setFeedback(err?.response?.data?.detail || err?.message || 'Clip upload failed');
            } finally {
                setBusy(false);
            }
            return;
        }

        try {
            const AudioCtx = window.AudioContext || window.webkitAudioContext;
            const ctx = new AudioCtx({ sampleRate: 16000 });
            if (ctx.state === 'suspended') await ctx.resume();
            const stream = await navigator.mediaDevices.getUserMedia({
                audio: { echoCancellation: true, noiseSuppression: true, autoGainControl: false, channelCount: 1 },
                video: false,
            });
            const source = ctx.createMediaStreamSource(stream);
            const processor = ctx.createScriptProcessor(2048, 1, 1);
            const mute = ctx.createGain();
            mute.gain.value = 0;
            const chunks = [];
            processor.onaudioprocess = (ev) => {
                chunks.push(new Float32Array(ev.inputBuffer.getChannelData(0)));
            };
            source.connect(processor);
            processor.connect(mute);
            mute.connect(ctx.destination);
            recorderRef.current = { chunks, sampleRate: ctx.sampleRate, processor, mute, source, stream, ctx };
            setIsRecordingClip(true);
            setFeedback('Recording voice calibration clip... click Stop & Save Clip when done.');
        } catch (err) {
            setFeedback(err?.message || 'Microphone access failed');
        }
    };

    const handleGenerateGcpPlan = async () => {
        setBusy(true);
        setFeedback('');
        try {
            const resp = await axios.post('/v1/voice/gcp/plan', {
                project_id: gcpProjectId.trim(),
                bucket_uri: gcpBucketUri.trim(),
                speaker_name: speakerName.trim() || 'sovereign_user',
                gpu_type: gcpGpuType,
                zone: 'us-central1-a',
                max_epochs: 250,
                max_run_hours: 4,
            });
            setGcpPlan(resp.data);
            setFeedback('Generated GCP Spot Piper VITS training command.');
        } catch (err) {
            setFeedback(err?.response?.data?.detail || err?.message || 'Plan generation failed');
        } finally {
            setBusy(false);
        }
    };

    const handleActivateVoice = async () => {
        setBusy(true);
        setFeedback('');
        try {
            const resp = await axios.post('/v1/voice/activate', {
                voice_name: voiceName.trim(),
                onnx_path: onnxPath.trim(),
                config_json_path: configJsonPath.trim(),
                did: activeDid || null,
            });
            setVoiceActivation(resp.data);
            setFeedback(`Activated Piper voice "${voiceName}" on local TTS.`);
            await refreshStatus();
        } catch (err) {
            setFeedback(err?.response?.data?.detail || err?.message || 'Voice activation failed');
        } finally {
            setBusy(false);
        }
    };

    const handleAddLoraSample = async () => {
        setBusy(true);
        setFeedback('');
        try {
            const resp = await axios.post('/v1/lora/sample', {
                user_prompt: loraUserPrompt.trim(),
                assistant_response: loraAssistantResponse.trim(),
                category: loraCategory,
            });
            setFeedback(`LoRA sample added (${resp.data.sample_count || 0} total curated samples).`);
            await refreshStatus();
        } catch (err) {
            setFeedback(err?.response?.data?.detail || err?.message || 'LoRA sample rejected');
        } finally {
            setBusy(false);
        }
    };

    const handleGenerateLoraPlan = async () => {
        setBusy(true);
        setFeedback('');
        try {
            const resp = await axios.post('/v1/lora/gcp/plan', {
                project_id: gcpProjectId.trim(),
                bucket_uri: gcpBucketUri.trim(),
                adapter_name: loraAdapterName.trim() || 'avatar_persona_nexus',
                base_model: loraBaseModel,
                gpu_type: gcpGpuType,
                zone: 'us-central1-a',
                max_steps: 400,
                max_run_hours: 3,
            });
            setLoraPlan(resp.data);
            setFeedback('Generated GCP Spot QLoRA training workflow plan.');
        } catch (err) {
            setFeedback(err?.response?.data?.detail || err?.message || 'LoRA plan failed');
        } finally {
            setBusy(false);
        }
    };

    const handleRegisterLoraAdapter = async () => {
        setBusy(true);
        setFeedback('');
        try {
            const resp = await axios.post('/v1/lora/register', {
                adapter_name: loraAdapterName.trim(),
                gguf_path: loraAdapterPath.trim(),
                vram_ceiling_gb: 3.0,
            });
            setFeedback(`Registered GGUF adapter "${resp.data?.adapter?.alias || loraAdapterName}".`);
            await refreshStatus();
        } catch (err) {
            setFeedback(err?.response?.data?.detail || err?.message || 'Adapter registration failed');
        } finally {
            setBusy(false);
        }
    };

    const identities = statusData?.identities || [];

    return (
        <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/80 p-4 backdrop-blur-sm">
            <div className="flex max-h-[88vh] w-full max-w-4xl flex-col overflow-hidden rounded-xl border border-cyan-500/40 bg-slate-950 text-slate-200 shadow-2xl">
                {/* Header */}
                <div className="flex items-center justify-between border-b border-slate-800 bg-slate-900/80 px-5 py-3">
                    <div className="flex items-center gap-2.5">
                        <ShieldCheck className="h-5 w-5 text-cyan-400" />
                        <div>
                            <h2 className="text-sm font-bold tracking-wide text-white uppercase">
                                Official Virtual ID & Sovereign Voice Studio
                            </h2>
                            <p className="font-mono text-[10px] text-slate-400">
                                DPAPI/AES-256-GCM Vault · Ed25519 did:key · Kinect Depth Anti-Spoofing · Zero-VRAM Piper
                            </p>
                        </div>
                    </div>
                    <button
                        type="button"
                        onClick={onClose}
                        className="rounded p-1.5 text-slate-400 hover:bg-slate-800 hover:text-white"
                    >
                        <X className="h-4 w-4" />
                    </button>
                </div>

                {/* Tab Strip */}
                <div className="flex items-center gap-2 border-b border-slate-800 bg-slate-900/40 px-5 py-2 text-xs">
                    <button
                        type="button"
                        onClick={() => setActiveTab('identity')}
                        className={`rounded px-3 py-1 font-semibold ${
                            activeTab === 'identity'
                                ? 'bg-cyan-950 text-cyan-300 border border-cyan-500/50'
                                : 'text-slate-400 hover:text-white'
                        }`}
                    >
                        Official Virtual ID
                    </button>
                    <button
                        type="button"
                        onClick={() => setActiveTab('voice')}
                        className={`rounded px-3 py-1 font-semibold ${
                            activeTab === 'voice'
                                ? 'bg-emerald-950 text-emerald-300 border border-emerald-500/50'
                                : 'text-slate-400 hover:text-white'
                        }`}
                    >
                        Sovereign Voice Studio
                    </button>
                    <button
                        type="button"
                        onClick={() => setActiveTab('lora')}
                        className={`rounded px-3 py-1 font-semibold ${
                            activeTab === 'lora'
                                ? 'bg-amber-950 text-amber-300 border border-amber-500/50'
                                : 'text-slate-400 hover:text-white'
                        }`}
                    >
                        Persona &amp; LoRA Studio
                    </button>
                    <div className="ml-auto font-mono text-[10px] text-slate-400">
                        Face: {statusData?.face_encoder || 'init'} · Voice: {statusData?.voice_encoder || 'init'}
                    </div>
                </div>

                {/* Body */}
                <div className="flex-1 space-y-4 overflow-y-auto p-5 text-xs">
                    {feedback && (
                        <div className="rounded border border-amber-500/40 bg-amber-950/30 px-3 py-2 font-mono text-[11px] text-amber-200">
                            {feedback}
                        </div>
                    )}

                    {activeTab === 'identity' ? (
                        <div className="grid grid-cols-1 gap-4 md:grid-cols-2">
                            {/* Left: Challenge & Enrollment */}
                            <div className="space-y-3 rounded-lg border border-slate-800 bg-slate-900/50 p-4">
                                <div className="font-bold uppercase tracking-wider text-cyan-400">
                                    1. Challenge & Enroll
                                </div>
                                <div className="space-y-2">
                                    <label className="block text-[11px] text-slate-400">Subject Display Name</label>
                                    <input
                                        type="text"
                                        value={subjectName}
                                        onChange={(e) => setSubjectName(e.target.value)}
                                        className="w-full rounded border border-slate-700 bg-slate-950 px-2.5 py-1.5 text-white focus:border-cyan-500 focus:outline-none"
                                    />
                                </div>

                                <div className="flex flex-wrap items-center gap-3 pt-1">
                                    <label className="flex items-center gap-2 text-[11px] text-slate-300">
                                        <input
                                            type="checkbox"
                                            checked={useLiveSensor}
                                            onChange={(e) => setUseLiveSensor(e.target.checked)}
                                            className="accent-cyan-500"
                                        />
                                        Use Live Backend Sensor (Kinect RGB-D / Active Cam)
                                    </label>
                                    <button
                                        type="button"
                                        onClick={captureBrowserSnapshot}
                                        disabled={busy}
                                        className="flex items-center gap-1 rounded border border-slate-600 px-2 py-1 text-[11px] text-slate-300 hover:bg-slate-800"
                                    >
                                        <Camera className="h-3.5 w-3.5" /> Browser Cam Fallback
                                    </button>
                                </div>

                                {browserImageB64 && !useLiveSensor && (
                                    <img
                                        src={browserImageB64}
                                        alt="Enrollment preview"
                                        className="h-24 w-32 rounded border border-cyan-500/40 object-cover"
                                    />
                                )}

                                <div className="flex flex-wrap gap-2 pt-1">
                                    <button
                                        type="button"
                                        onClick={handleIssueChallenge}
                                        disabled={busy}
                                        className="rounded border border-amber-500/60 bg-amber-950/40 px-2.5 py-1.5 text-amber-300 hover:bg-amber-900/50"
                                    >
                                        Issue Liveness Challenge
                                    </button>
                                    <button
                                        type="button"
                                        onClick={handleEnroll}
                                        disabled={busy}
                                        className="rounded border border-cyan-500 bg-cyan-950/60 px-3 py-1.5 font-semibold text-cyan-200 hover:bg-cyan-900/60"
                                    >
                                        Enroll Virtual ID
                                    </button>
                                </div>

                                {challenge && (
                                    <div className="space-y-1 rounded border border-amber-500/30 bg-black/50 p-2.5 font-mono text-[10px]">
                                        <div className="text-amber-300">Challenge: {challenge.challenge_id}</div>
                                        <div>Poses: {(challenge.pose_sequence || []).join(' -> ')}</div>
                                        <div>Phrase: &quot;{challenge.spoken_phrase}&quot;</div>
                                        <input
                                            type="text"
                                            value={observedPoses}
                                            onChange={(e) => setObservedPoses(e.target.value)}
                                            placeholder="Observed poses comma-separated"
                                            className="mt-1 w-full rounded border border-slate-700 bg-slate-950 px-2 py-1 text-slate-200"
                                        />
                                    </div>
                                )}

                                {enrollResult && (
                                    <div className="space-y-1.5 rounded border border-emerald-500/40 bg-emerald-950/20 p-2.5 font-mono text-[10px]">
                                        <div className="flex items-center gap-1 text-emerald-300">
                                            <CheckCircle2 className="h-3.5 w-3.5" /> {enrollResult.did}
                                        </div>
                                        <button
                                            type="button"
                                            onClick={handleVerifyManifest}
                                            className="rounded border border-emerald-500/50 px-2 py-0.5 text-emerald-300 hover:bg-emerald-900/40"
                                        >
                                            Verify Signed Provenance Manifest
                                        </button>
                                        {manifestResult && (
                                            <div className="text-cyan-300">
                                                Ed25519 Signature Valid: {String(manifestResult.valid)}
                                            </div>
                                        )}
                                    </div>
                                )}
                            </div>

                            {/* Right: Registered Identities & Live Verify */}
                            <div className="space-y-3 rounded-lg border border-slate-800 bg-slate-900/50 p-4">
                                <div className="flex items-center justify-between">
                                    <span className="font-bold uppercase tracking-wider text-emerald-400">
                                        2. Vaulted DIDs & Verification
                                    </span>
                                    <button
                                        type="button"
                                        onClick={handleVerify}
                                        disabled={busy || !activeDid}
                                        className="rounded border border-emerald-500/60 bg-emerald-950/50 px-2.5 py-1 text-[11px] font-semibold text-emerald-300 hover:bg-emerald-900/50 disabled:opacity-40"
                                    >
                                        Verify Active DID
                                    </button>
                                </div>

                                <div className="space-y-1.5 max-h-52 overflow-y-auto pr-1">
                                    {identities.length === 0 && (
                                        <div className="italic text-slate-500">No enrolled Virtual IDs yet.</div>
                                    )}
                                    {identities.map((id) => (
                                        <div
                                            key={id.did}
                                            onClick={() => setActiveDid(id.did)}
                                            className={`flex cursor-pointer items-center justify-between rounded border p-2 ${
                                                activeDid === id.did
                                                    ? 'border-cyan-500 bg-cyan-950/30'
                                                    : 'border-slate-800 bg-slate-950/60 hover:border-slate-700'
                                            }`}
                                        >
                                            <div className="min-w-0 pr-2">
                                                <div className="font-semibold text-white truncate">
                                                    {id.subject_name}
                                                </div>
                                                <div className="truncate font-mono text-[10px] text-cyan-400">
                                                    {id.did}
                                                </div>
                                            </div>
                                            <button
                                                type="button"
                                                title="Revoke DID (Law 6 Erasure)"
                                                onClick={(e) => {
                                                    e.stopPropagation();
                                                    handleRevokeDid(id.did);
                                                }}
                                                className="rounded p-1 text-slate-400 hover:bg-red-950/50 hover:text-red-400"
                                            >
                                                <Trash2 className="h-3.5 w-3.5" />
                                            </button>
                                        </div>
                                    ))}
                                </div>

                                {verifyResult && (
                                    <div className="rounded border border-cyan-500/30 bg-black/50 p-2.5 font-mono text-[10px] space-y-0.5">
                                        <div>
                                            Verified:{' '}
                                            <span
                                                className={
                                                    verifyResult.verified ? 'text-emerald-400' : 'text-red-400'
                                                }
                                            >
                                                {String(verifyResult.verified)}
                                            </span>
                                        </div>
                                        <div>Face Similarity: {verifyResult.face_similarity ?? 'n/a'}</div>
                                        <div>Liveness: {verifyResult.liveness_method}</div>
                                        <div>Reason: {verifyResult.reason}</div>
                                    </div>
                                )}
                            </div>
                        </div>
                    ) : activeTab === 'voice' ? (
                        <div className="grid grid-cols-1 gap-4 md:grid-cols-2">
                            {/* Left: Clip Recorder */}
                            <div className="space-y-3 rounded-lg border border-slate-800 bg-slate-900/50 p-4">
                                <div className="font-bold uppercase tracking-wider text-emerald-400">
                                    1. Record Sovereign Voice Dataset
                                </div>
                                <div className="space-y-2">
                                    <label className="block text-[11px] text-slate-400">Speaker ID</label>
                                    <input
                                        type="text"
                                        value={speakerName}
                                        onChange={(e) => setSpeakerName(e.target.value)}
                                        className="w-full rounded border border-slate-700 bg-slate-950 px-2.5 py-1.5 text-white"
                                    />
                                    <div className="flex items-center justify-between pt-1">
                                        <label className="text-[11px] text-slate-400">
                                            Calibration Prompt ({promptIndex + 1}/{VOICE_CALIBRATION_PROMPTS.length})
                                        </label>
                                        <div className="flex gap-1">
                                            <button
                                                type="button"
                                                onClick={() => selectPrompt(promptIndex - 1)}
                                                className="rounded border border-slate-700 px-2 py-0.5 text-[10px] text-slate-300 hover:bg-slate-800"
                                            >
                                                Prev
                                            </button>
                                            <button
                                                type="button"
                                                onClick={() => selectPrompt(promptIndex + 1)}
                                                className="rounded border border-slate-700 px-2 py-0.5 text-[10px] text-slate-300 hover:bg-slate-800"
                                            >
                                                Next
                                            </button>
                                        </div>
                                    </div>
                                    <textarea
                                        rows={2}
                                        value={clipTranscript}
                                        onChange={(e) => setClipTranscript(e.target.value)}
                                        className="w-full rounded border border-slate-700 bg-slate-950 px-2.5 py-1.5 text-white"
                                    />
                                </div>
                                <button
                                    type="button"
                                    onClick={toggleRecordClip}
                                    disabled={busy}
                                    className={`flex items-center gap-1.5 rounded border px-3 py-1.5 font-semibold ${
                                        isRecordingClip
                                            ? 'border-red-500 bg-red-950/60 text-red-300 animate-pulse'
                                            : 'border-emerald-500 bg-emerald-950/50 text-emerald-200 hover:bg-emerald-900/60'
                                    }`}
                                >
                                    {isRecordingClip ? (
                                        <>
                                            <Square className="h-3.5 w-3.5" /> Stop &amp; Save Clip
                                        </>
                                    ) : (
                                        <>
                                            <Mic className="h-3.5 w-3.5" /> Record Clip (16kHz PCM16)
                                        </>
                                    )}
                                </button>
                                {clipResult && (
                                    <div className="rounded border border-slate-700 bg-black/50 p-2 font-mono text-[10px]">
                                        {clipResult.accepted
                                            ? `Accepted · Clips: ${clipResult.clip_count} · Total: ${clipResult.total_duration_s}s`
                                            : `Rejected (${clipResult.reason || 'failed'})`}
                                    </div>
                                )}
                            </div>

                            {/* Right: GCP Plan & Activation */}
                            <div className="space-y-3 rounded-lg border border-slate-800 bg-slate-900/50 p-4">
                                <div className="flex items-center gap-1.5 font-bold uppercase tracking-wider text-cyan-400">
                                    <Cloud className="h-3.5 w-3.5" /> 2. GCP Spot Piper Plan &amp; Activation
                                </div>
                                <div className="grid grid-cols-2 gap-2">
                                    <input
                                        type="text"
                                        value={gcpProjectId}
                                        onChange={(e) => setGcpProjectId(e.target.value)}
                                        placeholder="GCP Project ID"
                                        className="rounded border border-slate-700 bg-slate-950 px-2 py-1 text-white"
                                    />
                                    <select
                                        value={gcpGpuType}
                                        onChange={(e) => setGcpGpuType(e.target.value)}
                                        className="rounded border border-slate-700 bg-slate-950 px-2 py-1 text-white"
                                    >
                                        <option value="nvidia-l4">Spot L4 (24GB)</option>
                                        <option value="nvidia-tesla-t4">Spot T4 (16GB)</option>
                                    </select>
                                </div>
                                <input
                                    type="text"
                                    value={gcpBucketUri}
                                    onChange={(e) => setGcpBucketUri(e.target.value)}
                                    placeholder="gs://bucket-uri"
                                    className="w-full rounded border border-slate-700 bg-slate-950 px-2 py-1 text-white"
                                />
                                <button
                                    type="button"
                                    onClick={handleGenerateGcpPlan}
                                    disabled={busy}
                                    className="rounded border border-cyan-500/60 bg-cyan-950/50 px-3 py-1.5 font-semibold text-cyan-300 hover:bg-cyan-900/50"
                                >
                                    Generate GCP Piper Training Plan
                                </button>
                                {Array.isArray(gcpPlan?.steps) && (
                                    <pre className="max-h-24 overflow-auto rounded border border-slate-800 bg-black/70 p-2 font-mono text-[10px] text-emerald-300">
                                        {gcpPlan.steps
                                            .map((s) => `# ${s.name}\n${(s.command || []).join(' ')}`)
                                            .join('\n\n')}
                                    </pre>
                                )}

                                <div className="border-t border-slate-800 pt-2 space-y-1.5">
                                    <div className="font-semibold text-amber-300">Activate Local Zero-VRAM Voice</div>
                                    <input
                                        type="text"
                                        value={voiceName}
                                        onChange={(e) => setVoiceName(e.target.value)}
                                        placeholder="Voice name"
                                        className="w-full rounded border border-slate-700 bg-slate-950 px-2 py-1 text-white"
                                    />
                                    <input
                                        type="text"
                                        value={onnxPath}
                                        onChange={(e) => setOnnxPath(e.target.value)}
                                        placeholder="static/voices/model.onnx"
                                        className="w-full rounded border border-slate-700 bg-slate-950 px-2 py-1 text-white"
                                    />
                                    <input
                                        type="text"
                                        value={configJsonPath}
                                        onChange={(e) => setConfigJsonPath(e.target.value)}
                                        placeholder="static/voices/model.onnx.json"
                                        className="w-full rounded border border-slate-700 bg-slate-950 px-2 py-1 text-white"
                                    />
                                    <button
                                        type="button"
                                        onClick={handleActivateVoice}
                                        disabled={busy}
                                        className="rounded border border-amber-500/60 bg-amber-950/40 px-3 py-1 font-semibold text-amber-200 hover:bg-amber-900/50"
                                    >
                                        Validate &amp; Activate Piper Voice
                                    </button>
                                    {voiceActivation && (
                                        <div className="font-mono text-[10px] text-emerald-300">
                                            Active TTS Backend: {voiceActivation.tts?.backend || 'piper'}
                                        </div>
                                    )}
                                </div>
                            </div>
                        </div>
                    ) : (
                        <div className="grid grid-cols-1 gap-4 md:grid-cols-2">
                            {/* Left: Curate Persona / Nexus-L / MCP Training Pairs */}
                            <div className="space-y-3 rounded-lg border border-slate-800 bg-slate-900/50 p-4">
                                <div className="flex items-center justify-between">
                                    <span className="font-bold uppercase tracking-wider text-amber-400">
                                        1. Curate Persona &amp; Nexus-L Dataset
                                    </span>
                                    <span className="font-mono text-[10px] text-slate-400">
                                        Samples: {loraStatus?.sample_count ?? 0}
                                    </span>
                                </div>
                                <div className="grid grid-cols-2 gap-2">
                                    <select
                                        value={loraCategory}
                                        onChange={(e) => setLoraCategory(e.target.value)}
                                        className="rounded border border-slate-700 bg-slate-950 px-2 py-1 text-white"
                                    >
                                        <option value="persona">Avatar Persona</option>
                                        <option value="nexus_l">Sandboxed Nexus-L</option>
                                        <option value="mcp_tool">MCP 8-Server Tool</option>
                                    </select>
                                    <input
                                        type="text"
                                        value={loraBaseModel}
                                        onChange={(e) => setLoraBaseModel(e.target.value)}
                                        placeholder="Qwen/Qwen3-1.7B"
                                        className="rounded border border-slate-700 bg-slate-950 px-2 py-1 text-white"
                                    />
                                </div>
                                <textarea
                                    rows={2}
                                    value={loraUserPrompt}
                                    onChange={(e) => setLoraUserPrompt(e.target.value)}
                                    placeholder="User prompt..."
                                    className="w-full rounded border border-slate-700 bg-slate-950 px-2.5 py-1.5 text-white"
                                />
                                <textarea
                                    rows={3}
                                    value={loraAssistantResponse}
                                    onChange={(e) => setLoraAssistantResponse(e.target.value)}
                                    placeholder="Assistant response (Law 8 & SAFE_LLM_NEXUS_COMMANDS enforced)..."
                                    className="w-full rounded border border-slate-700 bg-slate-950 px-2.5 py-1.5 text-white"
                                />
                                <button
                                    type="button"
                                    onClick={handleAddLoraSample}
                                    disabled={busy}
                                    className="rounded border border-amber-500/60 bg-amber-950/50 px-3 py-1.5 font-semibold text-amber-200 hover:bg-amber-900/50"
                                >
                                    Validate &amp; Append Sample
                                </button>
                            </div>

                            {/* Right: GCP Spot Plan & Local GGUF Registry */}
                            <div className="space-y-3 rounded-lg border border-slate-800 bg-slate-900/50 p-4">
                                <div className="flex items-center justify-between">
                                    <span className="flex items-center gap-1.5 font-bold uppercase tracking-wider text-cyan-400">
                                        <Cloud className="h-3.5 w-3.5" /> 2. GCP Spot QLoRA &amp; Adapter Registry
                                    </span>
                                    <span className="font-mono text-[10px] text-slate-400">
                                        gcloud: {loraStatus?.gcloud_installed ? 'READY' : 'MISSING'}
                                    </span>
                                </div>
                                <div className="grid grid-cols-2 gap-2">
                                    <input
                                        type="text"
                                        value={gcpProjectId}
                                        onChange={(e) => setGcpProjectId(e.target.value)}
                                        placeholder="GCP Project ID"
                                        className="rounded border border-slate-700 bg-slate-950 px-2 py-1 text-white"
                                    />
                                    <input
                                        type="text"
                                        value={gcpBucketUri}
                                        onChange={(e) => setGcpBucketUri(e.target.value)}
                                        placeholder="gs://bucket-uri"
                                        className="rounded border border-slate-700 bg-slate-950 px-2 py-1 text-white"
                                    />
                                </div>
                                <button
                                    type="button"
                                    onClick={handleGenerateLoraPlan}
                                    disabled={busy}
                                    className="rounded border border-cyan-500/60 bg-cyan-950/50 px-3 py-1.5 font-semibold text-cyan-300 hover:bg-cyan-900/50"
                                >
                                    Generate GCP Spot LoRA Plan
                                </button>
                                {Array.isArray(loraPlan?.steps) && (
                                    <pre className="max-h-24 overflow-auto rounded border border-slate-800 bg-black/70 p-2 font-mono text-[10px] text-emerald-300">
                                        {loraPlan.steps
                                            .map((s) => `# ${s.name}\n${(s.command || []).join(' ')}`)
                                            .join('\n\n')}
                                    </pre>
                                )}

                                <div className="border-t border-slate-800 pt-2 space-y-1.5">
                                    <div className="font-semibold text-emerald-300">Register Local GGUF LoRA Adapter</div>
                                    <input
                                        type="text"
                                        value={loraAdapterName}
                                        onChange={(e) => setLoraAdapterName(e.target.value)}
                                        placeholder="Adapter name"
                                        className="w-full rounded border border-slate-700 bg-slate-950 px-2 py-1 text-white"
                                    />
                                    <input
                                        type="text"
                                        value={loraAdapterPath}
                                        onChange={(e) => setLoraAdapterPath(e.target.value)}
                                        placeholder="models/adapters/adapter.gguf"
                                        className="w-full rounded border border-slate-700 bg-slate-950 px-2 py-1 text-white"
                                    />
                                    <button
                                        type="button"
                                        onClick={handleRegisterLoraAdapter}
                                        disabled={busy}
                                        className="rounded border border-emerald-500/60 bg-emerald-950/40 px-3 py-1 font-semibold text-emerald-200 hover:bg-emerald-900/50"
                                    >
                                        Validate &amp; Register GGUF Adapter
                                    </button>
                                </div>
                            </div>
                        </div>
                    )}
                </div>
            </div>
        </div>
    );
}
