/**
 * Browser WebSocket & REST client for Dual-Mode Living Avatar (`/v1/avatar/*`).
 */

export class LivingAvatarClient {
    constructor(options = {}) {
        const protocol = window.location.protocol === 'https:' ? 'wss:' : 'ws:';
        this.wsUrl = options.wsUrl || `${protocol}//${window.location.host}/v1/avatar/stream`;
        this.onState = options.onState || (() => {});
        this.onError = options.onError || (() => {});
        this.onConnectionChange = options.onConnectionChange || (() => {});
        this.reconnectDelayMs = options.reconnectDelayMs || 2000;
        this.ws = null;
        this.disposed = false;
        this.reconnectTimer = null;
    }

    async connect() {
        this.disposed = false;
        if (this.ws && this.ws.readyState === WebSocket.OPEN) {
            return;
        }
        if (this.reconnectTimer) {
            window.clearTimeout(this.reconnectTimer);
            this.reconnectTimer = null;
        }
        const socket = new WebSocket(this.wsUrl);
        this.ws = socket;

        await new Promise((resolve, reject) => {
            socket.onopen = () => {
                this.onConnectionChange(true);
                resolve();
            };
            socket.onerror = (err) => reject(err);
        });

        socket.onmessage = (event) => {
            if (typeof event.data !== 'string') return;
            try {
                const payload = JSON.parse(event.data);
                if (payload.type === 'avatar_state') {
                    this.onState(payload);
                } else if (payload.type === 'error') {
                    this.onError(payload.detail || 'Avatar stream error');
                }
            } catch {
                // Ignore malformed telemetry packets
            }
        };

        socket.onclose = () => {
            this.onConnectionChange(false);
            if (!this.disposed && !this.reconnectTimer) {
                this.reconnectTimer = window.setTimeout(() => {
                    this.reconnectTimer = null;
                    this.connect().catch(() => {});
                }, this.reconnectDelayMs);
            }
        };
    }

    setMode(mode, allowVideo = false) {
        if (this.ws && this.ws.readyState === WebSocket.OPEN) {
            this.ws.send(JSON.stringify({ type: 'set_mode', mode, allow_video: allowVideo }));
        }
    }

    sendViseme(viseme, weight = 0.85, speaking = true) {
        if (this.ws && this.ws.readyState === WebSocket.OPEN) {
            this.ws.send(JSON.stringify({ type: 'set_viseme', viseme, weight, speaking }));
        }
    }

    async captureFusionMesh(source = 'kinect_fusion') {
        const resp = await fetch('/v1/avatar/fusion/capture', {
            method: 'POST',
            headers: { 'Content-Type': 'application/json' },
            body: JSON.stringify({ source }),
        });
        if (!resp.ok) {
            throw new Error(`Fusion capture failed (${resp.status})`);
        }
        return resp.json();
    }

    disconnect() {
        this.disposed = true;
        if (this.reconnectTimer) {
            window.clearTimeout(this.reconnectTimer);
            this.reconnectTimer = null;
        }
        if (this.ws) {
            this.ws.close();
            this.ws = null;
        }
        this.onConnectionChange(false);
    }
}

export default LivingAvatarClient;
