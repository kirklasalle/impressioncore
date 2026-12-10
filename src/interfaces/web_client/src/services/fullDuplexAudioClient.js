/**
 * Browser full-duplex audio client for `/v1/audio/duplex`.
 * Uses WebRTC-grade browser constraints (`echoCancellation`, `noiseSuppression`,
 * `autoGainControl`) paired with 512-sample (32 ms @ 16 kHz) binary PCM16 frames,
 * scheduled WAV playback, viseme callbacks, and instant `barge_in` queue flush.
 */

const FRAME_SAMPLES = 512;
const TARGET_SAMPLE_RATE = 16000;

function base64ToArrayBuffer(b64) {
    const binary = atob(b64);
    const bytes = new Uint8Array(binary.length);
    for (let i = 0; i < binary.length; i += 1) {
        bytes[i] = binary.charCodeAt(i);
    }
    return bytes.buffer;
}

function downsampleToInt16(floatSamples, inputRate, targetRate = TARGET_SAMPLE_RATE) {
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
    let offsetResult = 0;
    let offsetBuffer = 0;
    while (offsetResult < newLength) {
        const nextOffsetBuffer = Math.min(
            floatSamples.length,
            Math.round((offsetResult + 1) * ratio),
        );
        let accum = 0;
        let count = 0;
        for (let i = offsetBuffer; i < nextOffsetBuffer; i += 1) {
            accum += floatSamples[i];
            count += 1;
        }
        const sample = count > 0 ? accum / count : 0;
        const clamped = Math.max(-1, Math.min(1, sample));
        out[offsetResult] = clamped < 0 ? clamped * 0x8000 : clamped * 0x7fff;
        offsetResult += 1;
        offsetBuffer = nextOffsetBuffer;
    }
    return out;
}

export class FullDuplexAudioClient {
    constructor(options = {}) {
        const protocol = window.location.protocol === 'https:' ? 'wss:' : 'ws:';
        this.wsUrl = options.wsUrl || `${protocol}//${window.location.host}/v1/audio/duplex`;
        this.onEvent = options.onEvent || (() => {});
        this.onViseme = options.onViseme || (() => {});
        this.ws = null;
        this.audioContext = null;
        this.mediaStream = null;
        this.processorNode = null;
        this.sourceNode = null;
        this.muteNode = null;
        this.activeSources = new Set();
        this.visemeTimers = [];
        this.nextPlayTime = 0;
        this.pcmAccumulator = new Int16Array(0);
    }

    async connect() {
        if (this.ws && this.ws.readyState === WebSocket.OPEN) {
            return;
        }
        this.ws = new WebSocket(this.wsUrl);
        this.ws.binaryType = 'arraybuffer';

        await new Promise((resolve, reject) => {
            this.ws.onopen = () => resolve();
            this.ws.onerror = (err) => reject(err);
        });

        this.ws.onmessage = async (event) => {
            if (typeof event.data !== 'string') return;
            let msg;
            try {
                msg = JSON.parse(event.data);
            } catch {
                return;
            }
            this.onEvent(msg);
            if (msg.type === 'barge_in') {
                this.flushPlayback();
            } else if (msg.type === 'audio_chunk' && msg.audio_b64) {
                await this.scheduleAudioChunk(msg);
            }
        };

        this.ws.onclose = () => {
            this.flushPlayback();
        };
    }

    async startMicrophone() {
        await this.connect();
        const AudioCtx = window.AudioContext || window.webkitAudioContext;
        if (!this.audioContext) {
            this.audioContext = new AudioCtx({ sampleRate: TARGET_SAMPLE_RATE });
        }
        if (this.audioContext.state === 'suspended') {
            await this.audioContext.resume();
        }
        this.mediaStream = await navigator.mediaDevices.getUserMedia({
            audio: {
                echoCancellation: true,
                noiseSuppression: true,
                autoGainControl: true,
                channelCount: 1,
                sampleRate: TARGET_SAMPLE_RATE,
            },
            video: false,
        });
        this.sourceNode = this.audioContext.createMediaStreamSource(this.mediaStream);
        this.processorNode = this.audioContext.createScriptProcessor(1024, 1, 1);
        this.processorNode.onaudioprocess = (ev) => {
            if (!this.ws || this.ws.readyState !== WebSocket.OPEN) return;
            const input = ev.inputBuffer.getChannelData(0);
            const pcm16 = downsampleToInt16(input, this.audioContext.sampleRate, TARGET_SAMPLE_RATE);
            const merged = new Int16Array(this.pcmAccumulator.length + pcm16.length);
            merged.set(this.pcmAccumulator);
            merged.set(pcm16, this.pcmAccumulator.length);

            let offset = 0;
            while (offset + FRAME_SAMPLES <= merged.length) {
                const frame = merged.subarray(offset, offset + FRAME_SAMPLES);
                this.ws.send(frame.buffer.slice(frame.byteOffset, frame.byteOffset + frame.byteLength));
                offset += FRAME_SAMPLES;
            }
            this.pcmAccumulator = merged.slice(offset);
        };
        this.sourceNode.connect(this.processorNode);
        this.muteNode = this.audioContext.createGain();
        this.muteNode.gain.value = 0;
        this.processorNode.connect(this.muteNode);
        this.muteNode.connect(this.audioContext.destination);
    }

    isConnected() {
        return Boolean(this.ws && this.ws.readyState === WebSocket.OPEN);
    }

    sendTextTurn(text) {
        if (this.ws && this.ws.readyState === WebSocket.OPEN) {
            this.ws.send(JSON.stringify({ type: 'text_turn', text }));
        }
    }

    interrupt(reason = 'user_barge_in') {
        this.flushPlayback();
        if (this.ws && this.ws.readyState === WebSocket.OPEN) {
            this.ws.send(JSON.stringify({ type: 'interrupt', reason }));
        }
    }

    async scheduleAudioChunk(msg) {
        const AudioCtx = window.AudioContext || window.webkitAudioContext;
        if (!this.audioContext) {
            this.audioContext = new AudioCtx();
        }
        if (this.audioContext.state === 'suspended') {
            await this.audioContext.resume();
        }
        const raw = base64ToArrayBuffer(msg.audio_b64);
        const decoded = await this.audioContext.decodeAudioData(raw);
        const source = this.audioContext.createBufferSource();
        source.buffer = decoded;
        source.connect(this.audioContext.destination);

        const now = this.audioContext.currentTime;
        const startAt = Math.max(now, this.nextPlayTime);
        this.nextPlayTime = startAt + decoded.duration;
        const delayMs = Math.max(0, (startAt - now) * 1000);

        if (Array.isArray(msg.visemes)) {
            for (const frame of msg.visemes) {
                const timer = window.setTimeout(() => {
                    this.onViseme(frame, msg.turn_id);
                }, delayMs + (frame.start_ms || 0));
                this.visemeTimers.push(timer);
            }
        }

        this.activeSources.add(source);
        source.onended = () => {
            this.activeSources.delete(source);
        };
        source.start(startAt);
    }

    flushPlayback() {
        for (const source of this.activeSources) {
            try {
                source.stop();
            } catch {
                // Ignore already-stopped audio nodes
            }
        }
        this.activeSources.clear();
        for (const timer of this.visemeTimers) {
            window.clearTimeout(timer);
        }
        this.visemeTimers = [];
        if (this.audioContext) {
            this.nextPlayTime = this.audioContext.currentTime;
        } else {
            this.nextPlayTime = 0;
        }
        this.onViseme({ viseme: 'sil', start_ms: 0, end_ms: 0, weight: 0.0 }, null);
    }

    disconnect() {
        this.flushPlayback();
        if (this.muteNode) {
            this.muteNode.disconnect();
            this.muteNode = null;
        }
        if (this.processorNode) {
            this.processorNode.disconnect();
            this.processorNode = null;
        }
        if (this.sourceNode) {
            this.sourceNode.disconnect();
            this.sourceNode = null;
        }
        if (this.mediaStream) {
            this.mediaStream.getTracks().forEach((track) => track.stop());
            this.mediaStream = null;
        }
        if (this.ws) {
            this.ws.close();
            this.ws = null;
        }
    }
}

export default FullDuplexAudioClient;
