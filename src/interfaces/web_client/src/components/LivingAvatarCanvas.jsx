import React, { useEffect, useRef, useState } from 'react';
import LivingAvatarClient from '../services/livingAvatarClient';

function project3D(x, y, z, yawDeg, pitchDeg, rollDeg, cx, cy, scale) {
    const yaw = (yawDeg * Math.PI) / 180;
    const pitch = (pitchDeg * Math.PI) / 180;
    const roll = (rollDeg * Math.PI) / 180;

    // Yaw around Y
    const x1 = x * Math.cos(yaw) + z * Math.sin(yaw);
    const z1 = -x * Math.sin(yaw) + z * Math.cos(yaw);
    // Pitch around X
    const y2 = y * Math.cos(pitch) - z1 * Math.sin(pitch);
    const z2 = y * Math.sin(pitch) + z1 * Math.cos(pitch);
    // Roll around Z
    const x3 = x1 * Math.cos(roll) - y2 * Math.sin(roll);
    const y3 = x1 * Math.sin(roll) + y2 * Math.cos(roll);

    const depth = Math.max(0.4, 2.2 - z2);
    const k = scale / depth;
    return { x: cx + x3 * k, y: cy - y3 * k, z: z2 };
}

function draw3DTwin(ctx, width, height, frame) {
    const cx = width * 0.5;
    const cy = height * 0.48;
    const pose = frame.head_pose || {};
    const gaze = frame.gaze || {};
    const bs = frame.blendshapes || {};

    const yaw = Number(pose.yaw || 0);
    const pitch = Number(pose.pitch || 0);
    const roll = Number(pose.roll || 0);
    const jawOpen = Number(bs.jawOpen || 0);
    const smile = Number(bs.mouthSmileLeft || 0);
    const pucker = Number(bs.mouthPucker || 0);
    const blink = Number(gaze.blink ?? bs.eyeBlinkLeft ?? 0);

    // Subtle spatial DOA arc
    if (typeof frame.audio_doa_deg === 'number') {
        const doaRad = ((frame.audio_doa_deg - 90) * Math.PI) / 180;
        ctx.strokeStyle = 'rgba(16, 185, 129, 0.7)';
        ctx.lineWidth = 3;
        ctx.beginPath();
        ctx.arc(cx, cy, Math.min(width, height) * 0.44, doaRad - 0.16, doaRad + 0.16);
        ctx.stroke();
    }

    // Shoulders / neck
    const leftShoulder = project3D(-0.34, -0.36, 0.0, yaw * 0.25, 0, 0, cx, cy, 420);
    const rightShoulder = project3D(0.34, -0.36, 0.0, yaw * 0.25, 0, 0, cx, cy, 420);
    ctx.strokeStyle = '#0ea5e9';
    ctx.lineWidth = 2.5;
    ctx.beginPath();
    ctx.moveTo(leftShoulder.x, leftShoulder.y);
    ctx.quadraticCurveTo(cx, cy + 52, rightShoulder.x, rightShoulder.y);
    ctx.stroke();

    // Projected head ring
    const headCenter = project3D(0, 0, 0, yaw, pitch, roll, cx, cy, 420);
    ctx.fillStyle = 'rgba(15, 23, 42, 0.88)';
    ctx.strokeStyle = frame.speaking ? '#10b981' : '#06b6d4';
    ctx.lineWidth = 2.5;
    ctx.beginPath();
    ctx.ellipse(headCenter.x, headCenter.y, 68, 86, (roll * Math.PI) / 180, 0, Math.PI * 2);
    ctx.fill();
    ctx.stroke();

    // TrueGaze Eyes (iris moves smoothly with VOR / saccade solver)
    const eyeShiftX = (Number(gaze.eye_yaw || 0) / 32) * 8;
    const eyeShiftY = (-Number(gaze.eye_pitch || 0) / 22) * 6;
    const eyeHeight = Math.max(1.5, 10 * (1 - blink));
    for (const side of [-1, 1]) {
        const ep = project3D(side * 0.095, 0.055, 0.12, yaw, pitch, roll, cx, cy, 420);
        ctx.fillStyle = '#e2e8f0';
        ctx.beginPath();
        ctx.ellipse(ep.x, ep.y, 13, eyeHeight, 0, 0, Math.PI * 2);
        ctx.fill();

        if (eyeHeight > 2.2) {
            ctx.fillStyle = '#06b6d4';
            ctx.beginPath();
            ctx.arc(ep.x + eyeShiftX, ep.y + eyeShiftY, 5.2, 0, Math.PI * 2);
            ctx.fill();
            ctx.fillStyle = '#020617';
            ctx.beginPath();
            ctx.arc(ep.x + eyeShiftX, ep.y + eyeShiftY, 2.3, 0, Math.PI * 2);
            ctx.fill();
        }
    }

    // Articulated Viseme Mouth
    const mp = project3D(0, -0.105, 0.12, yaw, pitch, roll, cx, cy, 420);
    const mouthW = Math.max(10, 26 - pucker * 12 + smile * 8);
    const mouthH = Math.max(2.5, 3 + jawOpen * 19);
    ctx.strokeStyle = '#38bdf8';
    ctx.fillStyle = 'rgba(2, 6, 23, 0.9)';
    ctx.lineWidth = 2;
    ctx.beginPath();
    ctx.ellipse(mp.x, mp.y + jawOpen * 6, mouthW, mouthH, (roll * Math.PI) / 180, 0, Math.PI * 2);
    ctx.fill();
    ctx.stroke();
}

function drawPhotorealMesh(ctx, width, height, frame, meshVertices) {
    const cx = width * 0.5;
    const cy = height * 0.5;
    const pose = frame.head_pose || {};
    const bs = frame.blendshapes || {};
    const yaw = Number(pose.yaw || 0);
    const pitch = Number(pose.pitch || 0);
    const roll = Number(pose.roll || 0);
    const jawOpen = Number(bs.jawOpen || 0);

    draw3DTwin(ctx, width, height, frame);

    const pts = meshVertices && meshVertices.length > 0 ? meshVertices : [];
    ctx.fillStyle = 'rgba(56, 189, 248, 0.72)';
    for (const v of pts) {
        const vx = Number(v[0] || 0) * 2.2;
        const vy = (Number(v[1] || 0) - (v[1] < -0.02 ? jawOpen * 0.025 : 0)) * 2.2;
        const vz = Number(v[2] || 0) * 2.2;
        const p = project3D(vx, vy, vz, yaw, pitch, roll, cx, cy, 440);
        ctx.beginPath();
        ctx.arc(p.x, p.y, 1.8, 0, Math.PI * 2);
        ctx.fill();
    }
}

export default function LivingAvatarCanvas({
    externalState = null,
    visemeSignal = null,
    onStateChange = null,
    compact = false,
    className = '',
}) {
    const canvasRef = useRef(null);
    const clientRef = useRef(null);
    const onStateChangeRef = useRef(onStateChange);
    const [avatarState, setAvatarState] = useState(externalState);
    const [fusionVertices, setFusionVertices] = useState([]);
    const [statusNote, setStatusNote] = useState('');
    const [wsConnected, setWsConnected] = useState(false);

    useEffect(() => {
        onStateChangeRef.current = onStateChange;
    }, [onStateChange]);

    useEffect(() => {
        if (externalState) {
            setAvatarState(externalState);
        }
    }, [externalState]);

    useEffect(() => {
        if (externalState) return undefined;
        const client = new LivingAvatarClient({
            onState: (msg) => {
                setAvatarState(msg);
                if (onStateChangeRef.current) onStateChangeRef.current(msg);
            },
            onConnectionChange: (connected) => setWsConnected(connected),
            onError: (err) => setStatusNote(String(err)),
        });
        clientRef.current = client;
        client.connect().catch((err) => setStatusNote(String(err?.message || err)));
        return () => {
            clientRef.current = null;
            client.disconnect();
        };
    }, [externalState]);

    useEffect(() => {
        if (!visemeSignal) return;
        const viseme = String(visemeSignal.viseme || 'sil');
        const weight = Number(visemeSignal.weight ?? 0.85);
        const speaking = visemeSignal.speaking ?? viseme !== 'sil';
        if (clientRef.current) {
            clientRef.current.sendViseme(viseme, weight, speaking);
        }
        setAvatarState((prev) => {
            if (!prev) return prev;
            return {
                ...prev,
                active_viseme: viseme,
                viseme_weight: weight,
                speaking,
            };
        });
    }, [visemeSignal]);

    useEffect(() => {
        const meshUrl = avatarState?.fusion_mesh_url;
        if (!meshUrl) return;
        let cancelled = false;
        fetch(meshUrl)
            .then((r) => (r.ok ? r.json() : null))
            .then((data) => {
                if (!cancelled && data && Array.isArray(data.vertices)) {
                    setFusionVertices(data.vertices);
                }
            })
            .catch(() => {});
        return () => {
            cancelled = true;
        };
    }, [avatarState?.fusion_mesh_url]);

    useEffect(() => {
        let rafId = 0;
        const render = () => {
            const canvas = canvasRef.current;
            if (canvas) {
                const ctx = canvas.getContext('2d');
                ctx.clearRect(0, 0, canvas.width, canvas.height);
                const frame = avatarState || {
                    avatar_mode: '3d_twin',
                    renderer_backend: 'webgl_3d_twin',
                    head_pose: { yaw: 0, pitch: 0, roll: 0 },
                    gaze: { eye_yaw: 0, eye_pitch: 0, blink: 0, cognitive_state: 'ATTENTIVE' },
                    blendshapes: {},
                };
                if (frame.avatar_mode === 'photoreal') {
                    drawPhotorealMesh(ctx, canvas.width, canvas.height, frame, fusionVertices);
                } else {
                    draw3DTwin(ctx, canvas.width, canvas.height, frame);
                }
            }
            rafId = window.requestAnimationFrame(render);
        };
        rafId = window.requestAnimationFrame(render);
        return () => window.cancelAnimationFrame(rafId);
    }, [avatarState, fusionVertices]);

    const handleModeSwitch = (mode) => {
        if (clientRef.current) {
            clientRef.current.setMode(mode, mode === 'photoreal');
            return;
        }
        fetch('/v1/avatar/mode', {
            method: 'POST',
            headers: { 'Content-Type': 'application/json' },
            body: JSON.stringify({ mode, allow_video: mode === 'photoreal' }),
        }).catch((err) => setStatusNote(String(err?.message || err)));
    };

    const handleScanHead = async () => {
        try {
            const resp = await fetch('/v1/avatar/fusion/capture', {
                method: 'POST',
                headers: { 'Content-Type': 'application/json' },
                body: JSON.stringify({ source: 'kinect_fusion' }),
            });
            const data = await resp.json();
            setStatusNote(`Scanned ${data.vertex_count || 0} verts`);
        } catch (err) {
            setStatusNote(String(err?.message || err));
        }
    };

    const handleCapturePortrait = async () => {
        try {
            const resp = await fetch('/v1/avatar/photoreal/reference', {
                method: 'POST',
                headers: { 'Content-Type': 'application/json' },
                body: JSON.stringify({ use_live_sensor: true }),
            });
            const data = await resp.json();
            if (!resp.ok) {
                setStatusNote(data?.detail || `Portrait capture failed (${resp.status})`);
                return;
            }
            setStatusNote(`Portrait ready (${data?.photoreal?.active_backend || 'photoreal'})`);
        } catch (err) {
            setStatusNote(String(err?.message || err));
        }
    };

    const activeMode = avatarState?.avatar_mode || '3d_twin';
    const backend = avatarState?.renderer_backend || 'webgl_3d_twin';
    const showPhotorealStream =
        activeMode === 'photoreal' &&
        (backend === 'photoreal_portrait_cpu' || backend === 'musetalk_video');
    const vramCeiling = Number(avatarState?.vram_ceiling_gb ?? 3.0);
    const vramUsed = Number(avatarState?.vram_used_gb ?? 0.0);
    const canvasW = compact ? 320 : 360;
    const canvasH = compact ? 210 : 260;

    return (
        <div className={`rounded-lg border border-slate-700 bg-slate-950/90 p-2.5 text-slate-200 ${className}`}>
            <div className="mb-2 flex flex-wrap items-center justify-between gap-1 text-[11px]">
                <div className="flex items-center gap-1.5 font-mono text-cyan-400">
                    <span
                        className={`inline-block h-2 w-2 rounded-full ${
                            avatarState?.speaking
                                ? 'bg-emerald-400 animate-pulse'
                                : wsConnected
                                  ? 'bg-cyan-400'
                                  : 'bg-slate-500'
                        }`}
                    />
                    <span className="truncate">
                        {activeMode.toUpperCase()} · {backend}
                    </span>
                </div>
                <div className="flex gap-1">
                    <button
                        type="button"
                        onClick={() => handleModeSwitch('3d_twin')}
                        className={`rounded border px-1.5 py-0.5 transition-colors ${
                            activeMode === '3d_twin'
                                ? 'border-cyan-400 bg-cyan-950/80 text-cyan-200'
                                : 'border-cyan-500/40 text-cyan-300 hover:bg-cyan-950/50'
                        }`}
                    >
                        3D Twin
                    </button>
                    <button
                        type="button"
                        onClick={() => handleModeSwitch('photoreal')}
                        className={`rounded border px-1.5 py-0.5 transition-colors ${
                            activeMode === 'photoreal'
                                ? 'border-emerald-400 bg-emerald-950/80 text-emerald-200'
                                : 'border-emerald-500/40 text-emerald-300 hover:bg-emerald-950/50'
                        }`}
                    >
                        Photoreal
                    </button>
                    <button
                        type="button"
                        onClick={handleScanHead}
                        className="rounded border border-amber-500/60 px-1.5 py-0.5 text-amber-300 hover:bg-amber-950"
                    >
                        Scan ID
                    </button>
                    <button
                        type="button"
                        onClick={handleCapturePortrait}
                        className="rounded border border-emerald-500/60 px-1.5 py-0.5 text-emerald-300 hover:bg-emerald-950"
                    >
                        Portrait
                    </button>
                </div>
            </div>
            {showPhotorealStream ? (
                <img
                    src="/v1/avatar/video/stream"
                    alt="Mode B Photoreal Living Avatar"
                    style={{ width: canvasW, height: canvasH }}
                    className="w-full rounded bg-slate-900/70 object-contain"
                />
            ) : (
                <canvas ref={canvasRef} width={canvasW} height={canvasH} className="w-full rounded bg-slate-900/70" />
            )}
            <div className="mt-1.5 flex flex-wrap items-center justify-between gap-1 font-mono text-[10px] text-slate-400">
                <span>
                    {avatarState?.gaze?.cognitive_state || 'ATTENTIVE'}
                    {avatarState?.speaking ? ` · SPEAKING(${avatarState?.active_viseme || 'AA'})` : ''}
                </span>
                <span>
                    {typeof avatarState?.audio_doa_deg === 'number'
                        ? `DOA ${avatarState.audio_doa_deg.toFixed(1)}° · `
                        : ''}
                    VRAM {vramUsed.toFixed(1)}/{vramCeiling.toFixed(1)}G
                </span>
            </div>
            {statusNote && (
                <div className="mt-1 truncate font-mono text-[10px] text-amber-300">{statusNote}</div>
            )}
            {!statusNote && (
                <div className="mt-0.5 truncate font-mono text-[10px] text-slate-500">
                    Sensor: {avatarState?.sensor_source || 'simulated'}
                </div>
            )}
        </div>
    );
}
