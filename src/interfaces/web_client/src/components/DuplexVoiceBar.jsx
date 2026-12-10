import React, { useEffect, useRef, useState } from 'react';
import { Mic, MicOff, Square, Radio } from 'lucide-react';
import FullDuplexAudioClient from '../services/fullDuplexAudioClient';

export default function DuplexVoiceBar({
    onUserTranscript = null,
    onAssistantDelta = null,
    onAssistantDone = null,
    onViseme = null,
    onLog = null,
}) {
    const clientRef = useRef(null);
    const callbacksRef = useRef({
        onUserTranscript,
        onAssistantDelta,
        onAssistantDone,
        onViseme,
        onLog,
    });
    const visemeSeqRef = useRef(0);

    const [duplexActive, setDuplexActive] = useState(false);
    const [duplexState, setDuplexState] = useState('IDLE');
    const [backends, setBackends] = useState({ vad: 'unknown', tts: 'unknown' });
    const [lastMetrics, setLastMetrics] = useState(null);
    const [errorNote, setErrorNote] = useState('');

    useEffect(() => {
        callbacksRef.current = {
            onUserTranscript,
            onAssistantDelta,
            onAssistantDone,
            onViseme,
            onLog,
        };
    }, [onUserTranscript, onAssistantDelta, onAssistantDone, onViseme, onLog]);

    useEffect(() => {
        return () => {
            if (clientRef.current) {
                clientRef.current.disconnect();
                clientRef.current = null;
            }
        };
    }, []);

    const ensureClient = () => {
        if (clientRef.current) {
            return clientRef.current;
        }
        const client = new FullDuplexAudioClient({
            onViseme: (frame, turnId) => {
                visemeSeqRef.current += 1;
                if (callbacksRef.current.onViseme) {
                    callbacksRef.current.onViseme({
                        viseme: frame?.viseme || 'sil',
                        weight: Number(frame?.weight ?? 0.0),
                        speaking: (frame?.viseme || 'sil') !== 'sil',
                        turnId,
                        seq: visemeSeqRef.current,
                    });
                }
            },
            onEvent: (msg) => {
                const type = msg?.type;
                if (type === 'session_ready') {
                    setBackends({
                        vad: msg.vad_backend || 'silero',
                        tts: msg.tts_backend || 'piper',
                    });
                    if (callbacksRef.current.onLog) {
                        callbacksRef.current.onLog(
                            'DUPLEX',
                            `Session Ready (VAD=${msg.vad_backend}, TTS=${msg.tts_backend})`,
                        );
                    }
                } else if (type === 'vad_state') {
                    if (msg.state === 'speech_onset') {
                        setDuplexState('LISTENING');
                    } else if (msg.state === 'utterance_complete') {
                        setDuplexState('THINKING');
                    }
                } else if (type === 'transcript' && msg.text) {
                    if (callbacksRef.current.onUserTranscript) {
                        callbacksRef.current.onUserTranscript(msg.text, msg.turn_id, msg.latency_ms);
                    }
                } else if (type === 'token' && msg.delta) {
                    if (callbacksRef.current.onAssistantDelta) {
                        callbacksRef.current.onAssistantDelta(msg.delta, msg.turn_id);
                    }
                } else if (type === 'audio_chunk') {
                    setDuplexState('SPEAKING');
                } else if (type === 'barge_in') {
                    setDuplexState('IDLE');
                    if (callbacksRef.current.onAssistantDone) {
                        callbacksRef.current.onAssistantDone('', msg.cancelled_turn_id, true, null);
                    }
                    if (callbacksRef.current.onLog) {
                        callbacksRef.current.onLog('DUPLEX', `Barge-in triggered (${msg.reason || 'vad'})`);
                    }
                } else if (type === 'turn_complete') {
                    setDuplexState('IDLE');
                    if (msg.metrics) {
                        setLastMetrics(msg.metrics);
                    }
                    if (callbacksRef.current.onAssistantDone) {
                        callbacksRef.current.onAssistantDone(
                            msg.text || '',
                            msg.turn_id,
                            Boolean(msg.cancelled),
                            msg.metrics || null,
                        );
                    }
                } else if (type === 'error') {
                    const detail = String(msg.detail || 'Duplex audio error');
                    setErrorNote(detail);
                    setDuplexState('IDLE');
                    if (callbacksRef.current.onLog) {
                        callbacksRef.current.onLog('ERROR', `Duplex error: ${detail}`);
                    }
                }
            },
        });
        clientRef.current = client;
        return client;
    };

    const toggleDuplex = async () => {
        setErrorNote('');
        if (duplexActive) {
            if (clientRef.current) {
                clientRef.current.disconnect();
                clientRef.current = null;
            }
            setDuplexActive(false);
            setDuplexState('IDLE');
            if (callbacksRef.current.onViseme) {
                visemeSeqRef.current += 1;
                callbacksRef.current.onViseme({
                    viseme: 'sil',
                    weight: 0.0,
                    speaking: false,
                    seq: visemeSeqRef.current,
                });
            }
            if (callbacksRef.current.onLog) {
                callbacksRef.current.onLog('DUPLEX', 'Full-Duplex Live Stream Stopped.');
            }
            return;
        }

        try {
            const client = ensureClient();
            await client.startMicrophone();
            setDuplexActive(true);
            setDuplexState('LISTENING');
            if (callbacksRef.current.onLog) {
                callbacksRef.current.onLog('DUPLEX', 'Full-Duplex WebRTC AEC Mic Connected.');
            }
        } catch (err) {
            const detail = String(err?.message || err || 'Mic permission or WebSocket failed');
            setErrorNote(detail);
            setDuplexActive(false);
            setDuplexState('IDLE');
            if (clientRef.current) {
                clientRef.current.disconnect();
                clientRef.current = null;
            }
            if (callbacksRef.current.onLog) {
                callbacksRef.current.onLog('ERROR', `Full-Duplex start failed: ${detail}`);
            }
        }
    };

    const handleBargeIn = () => {
        if (!clientRef.current) return;
        clientRef.current.interrupt('operator_barge_in');
        setDuplexState('IDLE');
        if (callbacksRef.current.onViseme) {
            visemeSeqRef.current += 1;
            callbacksRef.current.onViseme({
                viseme: 'sil',
                weight: 0.0,
                speaking: false,
                seq: visemeSeqRef.current,
            });
        }
    };

    const canBargeIn = duplexActive && (duplexState === 'THINKING' || duplexState === 'SPEAKING');

    return (
        <div className="max-w-4xl mx-auto mb-2 flex flex-wrap items-center justify-between gap-2 rounded-lg border border-slate-700/80 bg-slate-950/90 px-3 py-1.5 text-[11px] font-mono">
            <div className="flex items-center gap-2">
                <button
                    type="button"
                    onClick={toggleDuplex}
                    className={`flex items-center gap-1.5 rounded border px-2.5 py-1 font-semibold transition-all ${
                        duplexActive
                            ? 'border-emerald-400 bg-emerald-950/70 text-emerald-300 animate-pulse'
                            : 'border-cyan-600/70 bg-cyan-950/40 text-cyan-300 hover:bg-cyan-900/50'
                    }`}
                >
                    {duplexActive ? <Mic className="w-3.5 h-3.5" /> : <MicOff className="w-3.5 h-3.5" />}
                    {duplexActive ? 'Full-Duplex Live' : 'Start Full-Duplex'}
                </button>

                <button
                    type="button"
                    onClick={handleBargeIn}
                    disabled={!canBargeIn}
                    className="flex items-center gap-1 rounded border border-amber-500/60 bg-amber-950/40 px-2 py-1 text-amber-300 hover:bg-amber-900/50 disabled:opacity-35 disabled:cursor-not-allowed"
                >
                    <Square className="w-3 h-3" />
                    Barge-In
                </button>

                <span
                    className={`inline-flex items-center gap-1 rounded border px-2 py-0.5 text-[10px] ${
                        duplexState === 'SPEAKING'
                            ? 'border-emerald-500/50 bg-emerald-950/60 text-emerald-300'
                            : duplexState === 'THINKING'
                              ? 'border-amber-500/50 bg-amber-950/60 text-amber-300'
                              : duplexState === 'LISTENING'
                                ? 'border-cyan-500/50 bg-cyan-950/60 text-cyan-300'
                                : 'border-slate-700 bg-slate-900 text-slate-400'
                    }`}
                >
                    <Radio className="w-2.5 h-2.5" />
                    {duplexState}
                </span>
            </div>

            <div className="flex flex-wrap items-center gap-3 text-[10px] text-slate-400">
                <span>VAD: {backends.vad}</span>
                <span>TTS: {backends.tts}</span>
                {lastMetrics?.llm_ttft_ms != null && (
                    <span className="text-cyan-300">TTFT: {lastMetrics.llm_ttft_ms}ms</span>
                )}
                {lastMetrics?.total_first_audio_ms != null && (
                    <span className="text-emerald-300">1st Audio: {lastMetrics.total_first_audio_ms}ms</span>
                )}
                {errorNote && <span className="text-red-400 truncate max-w-[220px]">{errorNote}</span>}
            </div>
        </div>
    );
}
