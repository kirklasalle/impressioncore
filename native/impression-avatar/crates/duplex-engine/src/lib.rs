//! ImpressionCore Standalone Full-Duplex Conversational Spine (`0` Python FastAPI overhead)
//! - Zero-Disk-I/O Persistent `piper.exe --output_raw` -> Win32 WASAPI Shared-Mode Speaker Queue
//! - Live WASAPI Speaker RMS + Phoneme Viseme Timeline Synchronizer (`<2 ms` Barge-In Flush)
//! - Loopback `llama-server.exe` (`127.0.0.1:8081`) Supervisor + Pure-Rust HTTP/1.1 SSE Streamer
//! - 10 Laws `SAFE_LLM_NEXUS_COMMANDS` Sandbox + `.mcp`-Confined JSON-RPC 2.0 Stdio Client
//! - Streaming 16 kHz Full-Duplex VAD + Local CPU Whisper Int8 Stdio Transcriber

use std::collections::VecDeque;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpStream};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use impression_avatar_core::is_safe_nexus_command;
use impression_kinect_ffi::Win32KillOnCloseJob;
use impression_media_onnx::MediaOrtBridge;
use serde_json::{json, Value};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

// ============================================================================
// 1. STREAMING `<think>` STRIPPER & CLAUSE SPLITTER
// ============================================================================

#[derive(Default)]
pub struct ThinkingTagFilter {
    buffer: String,
    in_think: bool,
}

impl ThinkingTagFilter {
    pub fn feed(&mut self, delta: &str) -> String {
        self.buffer.push_str(delta);
        let mut emitted = String::new();

        loop {
            if self.in_think {
                if let Some(end_idx) = self.buffer.find("</think>") {
                    self.buffer.drain(..end_idx + "</think>".len());
                    self.in_think = false;
                } else {
                    let keep = self.buffer.len().min(7);
                    let drain_len = self.buffer.len().saturating_sub(keep);
                    // Respect UTF-8 char boundaries
                    let safe_drain = self
                        .buffer
                        .char_indices()
                        .map(|(i, _)| i)
                        .take_while(|&i| i <= drain_len)
                        .last()
                        .unwrap_or(0);
                    self.buffer.drain(..safe_drain);
                    break;
                }
            } else if let Some(start_idx) = self.buffer.find("<think>") {
                emitted.push_str(&self.buffer[..start_idx]);
                self.buffer.drain(..start_idx + "<think>".len());
                self.in_think = true;
            } else {
                let keep = if self.buffer.contains('<') {
                    self.buffer.len().min(7)
                } else {
                    0
                };
                let emit_len = self.buffer.len().saturating_sub(keep);
                let safe_emit = if keep == 0 {
                    self.buffer.len()
                } else {
                    self.buffer
                        .char_indices()
                        .map(|(i, _)| i)
                        .take_while(|&i| i <= emit_len)
                        .last()
                        .unwrap_or(0)
                };
                if safe_emit == 0 {
                    break;
                }
                emitted.push_str(&self.buffer[..safe_emit]);
                self.buffer.drain(..safe_emit);
                break;
            }
        }
        emitted
    }

    pub fn flush(&mut self) -> String {
        let out = if self.in_think {
            String::new()
        } else {
            self.buffer.clone()
        };
        self.buffer.clear();
        self.in_think = false;
        out
    }
}

#[derive(Default)]
pub struct ClauseSplitter {
    buf: String,
}

impl ClauseSplitter {
    pub fn push(&mut self, text: &str) -> Vec<String> {
        self.buf.push_str(text);
        let mut clauses = Vec::new();

        loop {
            let mut split_at: Option<usize> = None;
            for (idx, ch) in self.buf.char_indices() {
                let next_idx = idx + ch.len_utf8();
                let is_hard_stop = matches!(ch, '.' | '!' | '?' | ';' | '\n');
                let is_soft_stop = ch == ',' && next_idx >= 38;
                if (is_hard_stop && next_idx >= 8) || is_soft_stop {
                    split_at = Some(next_idx);
                    break;
                }
            }
            if let Some(end) = split_at {
                let piece = self.buf[..end].trim().to_string();
                self.buf.drain(..end);
                if !piece.is_empty() {
                    clauses.push(piece);
                }
            } else {
                break;
            }
        }
        clauses
    }

    pub fn flush(&mut self) -> Option<String> {
        let rem = self.buf.trim().to_string();
        self.buf.clear();
        if rem.is_empty() {
            None
        } else {
            Some(rem)
        }
    }
}

// ============================================================================
// 2. PHONEME-TO-15-VISEME SCHEDULER & LIVE WASAPI SPEAKER CLOCK
// ============================================================================

#[derive(Clone, Debug)]
pub struct ScheduledViseme {
    pub viseme: &'static str,
    pub base_weight: f32,
    pub duration_ms: f32,
}

pub fn estimate_clause_visemes(text: &str) -> Vec<ScheduledViseme> {
    let lower = text.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let mut out = Vec::with_capacity(bytes.len().max(2));
    let mut i = 0usize;

    while i < bytes.len() {
        if i + 1 < bytes.len() {
            let pair = &bytes[i..i + 2];
            let digraph = match pair {
                b"th" => Some("TH"),
                b"ch" | b"sh" => Some("CH"),
                b"ng" => Some("nn"),
                _ => None,
            };
            if let Some(v) = digraph {
                out.push(ScheduledViseme {
                    viseme: v,
                    base_weight: 0.82,
                    duration_ms: 68.0,
                });
                i += 2;
                continue;
            }
        }
        let single = match bytes[i] {
            b'a' | b'h' => Some(("AA", 0.90, 72.0)),
            b'e' => Some(("E", 0.76, 66.0)),
            b'i' | b'y' => Some(("I", 0.74, 62.0)),
            b'o' => Some(("O", 0.88, 72.0)),
            b'u' | b'w' => Some(("U", 0.86, 68.0)),
            b'm' | b'b' | b'p' => Some(("MBP", 0.92, 58.0)),
            b'f' | b'v' => Some(("FV", 0.80, 58.0)),
            b'l' => Some(("L", 0.72, 56.0)),
            b'r' => Some(("RR", 0.74, 58.0)),
            b's' | b'z' => Some(("SS", 0.72, 56.0)),
            b'c' | b'k' | b'g' | b'q' => Some(("kk", 0.74, 54.0)),
            b'd' | b't' => Some(("DD", 0.74, 54.0)),
            b'n' => Some(("nn", 0.72, 54.0)),
            b'j' => Some(("CH", 0.78, 58.0)),
            b'.' | b',' | b'!' | b'?' | b';' => Some(("sil", 0.0, 95.0)),
            _ => None,
        };
        if let Some((viseme, base_weight, duration_ms)) = single {
            out.push(ScheduledViseme {
                viseme,
                base_weight,
                duration_ms,
            });
        }
        i += 1;
    }

    if out.is_empty() {
        out.push(ScheduledViseme {
            viseme: "sil",
            base_weight: 0.0,
            duration_ms: 40.0,
        });
    }
    out
}

#[derive(Default)]
pub struct LiveVisemeClock {
    queue: VecDeque<ScheduledViseme>,
    elapsed_in_front_ms: f32,
}

impl LiveVisemeClock {
    pub fn push_clause(&mut self, text: &str) {
        for item in estimate_clause_visemes(text) {
            self.queue.push_back(item);
        }
    }

    pub fn flush(&mut self) {
        self.queue.clear();
        self.elapsed_in_front_ms = 0.0;
    }

    /// Advance viseme timeline locked to live WASAPI speaker playback & live RMS waveform.
    pub fn step(
        &mut self,
        dt_s: f32,
        speaker_playing: bool,
        speaker_rms: f32,
    ) -> (&'static str, f32, bool) {
        if !speaker_playing {
            if !self.queue.is_empty() && speaker_rms < 0.003 {
                self.flush();
            }
            return ("sil", 0.0, false);
        }

        let dt_ms = (dt_s * 1000.0).clamp(1.0, 100.0);
        self.elapsed_in_front_ms += dt_ms;

        while let Some(front) = self.queue.front() {
            if self.elapsed_in_front_ms >= front.duration_ms && self.queue.len() > 1 {
                self.elapsed_in_front_ms -= front.duration_ms;
                self.queue.pop_front();
            } else {
                break;
            }
        }

        if let Some(cur) = self.queue.front() {
            let amp_boost = (0.48 + speaker_rms * 2.4).clamp(0.35, 1.15);
            let weight = (cur.base_weight * amp_boost).clamp(0.0, 1.0);
            (cur.viseme, weight, cur.viseme != "sil")
        } else if speaker_rms > 0.015 {
            ("AA", (speaker_rms * 3.2).clamp(0.2, 0.85), true)
        } else {
            ("sil", 0.0, true)
        }
    }
}

// ============================================================================
// 3. ZERO-DISK-I/O PERSISTENT `piper.exe --output_raw` -> WASAPI ENGINE
// ============================================================================

struct PiperProcess {
    stdin: ChildStdin,
    child: Child,
    write_epoch: Arc<AtomicU64>,
    cancelled: Arc<AtomicBool>,
}

pub struct PiperZeroDiskTts {
    piper_exe: PathBuf,
    onnx_path: PathBuf,
    job_guard: Arc<Win32KillOnCloseJob>,
    media_bridge: Arc<MediaOrtBridge>,
    process: Mutex<Option<PiperProcess>>,
    dirty_barge_in: AtomicBool,
    pub voice_name: String,
    pub sample_rate: i32,
    active_epoch: Arc<AtomicU64>,
}

impl PiperZeroDiskTts {
    fn spawn_process(
        piper_exe: &Path,
        onnx_path: &Path,
        job_guard: &Win32KillOnCloseJob,
        media_bridge: Arc<MediaOrtBridge>,
        active_epoch: Arc<AtomicU64>,
    ) -> Result<PiperProcess, String> {
        let mut child = Command::new(piper_exe)
            .args([
                "--model",
                &onnx_path.to_string_lossy(),
                "--output_raw",
                "--quiet",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|e| format!("Failed spawning piper.exe: {e}"))?;

        let _ = job_guard.assign_child(&child);
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| "piper.exe stdin unavailable".to_string())?;
        let mut stdout = child
            .stdout
            .take()
            .ok_or_else(|| "piper.exe stdout unavailable".to_string())?;

        let write_epoch = Arc::new(AtomicU64::new(0));
        let cancelled = Arc::new(AtomicBool::new(false));
        let reader_active_epoch = Arc::clone(&active_epoch);
        let reader_write_epoch = Arc::clone(&write_epoch);
        let reader_cancelled = Arc::clone(&cancelled);

        thread::Builder::new()
            .name("piper-raw-pcm-pump".to_string())
            .spawn(move || {
                let mut byte_buf = [0u8; 4096];
                let mut carry: Option<u8> = None;
                let mut sample_vec = Vec::<i16>::with_capacity(2049);

                while let Ok(n) = stdout.read(&mut byte_buf) {
                    if n == 0 || reader_cancelled.load(Ordering::Acquire) {
                        break;
                    }
                    let slice = &byte_buf[..n];
                    sample_vec.clear();
                    let mut idx = 0usize;
                    if let Some(prev) = carry.take() {
                        sample_vec.push(i16::from_le_bytes([prev, slice[0]]));
                        idx = 1;
                    }
                    while idx + 1 < slice.len() {
                        sample_vec.push(i16::from_le_bytes([slice[idx], slice[idx + 1]]));
                        idx += 2;
                    }
                    if idx < slice.len() {
                        carry = Some(slice[idx]);
                    }

                    // Drop stale audio if this instance was cancelled or superseded by barge-in
                    if reader_cancelled.load(Ordering::Acquire) {
                        break;
                    }
                    let write_ep = reader_write_epoch.load(Ordering::Acquire);
                    let active_ep = reader_active_epoch.load(Ordering::Acquire);
                    if write_ep == active_ep && !sample_vec.is_empty() {
                        let _ = media_bridge.audio_out_queue_pcm16(&sample_vec);
                    }
                }
            })
            .map_err(|e| format!("Failed spawning piper stdout pump: {e}"))?;

        Ok(PiperProcess {
            stdin,
            child,
            write_epoch,
            cancelled,
        })
    }

    fn terminate_process(mut proc: PiperProcess) {
        proc.cancelled.store(true, Ordering::Release);
        drop(proc.stdin);
        let _ = proc.child.kill();
        let _ = proc.child.wait();
    }

    pub fn discover_and_spawn(
        repo_root: &Path,
        job_guard: Arc<Win32KillOnCloseJob>,
        media_bridge: Arc<MediaOrtBridge>,
        active_epoch: Arc<AtomicU64>,
    ) -> Result<Self, String> {
        let piper_exe = [
            repo_root
                .join("bin")
                .join("piper")
                .join("piper")
                .join("piper.exe"),
            repo_root.join("bin").join("piper").join("piper.exe"),
        ]
        .into_iter()
        .find(|p| p.is_file())
        .ok_or_else(|| "piper.exe not found under bin/piper/".to_string())?;

        let voices_dir = repo_root.join("static").join("voices");
        let mut model_onnx: Option<PathBuf> = None;
        if let Ok(entries) = fs::read_dir(&voices_dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.extension().and_then(|e| e.to_str()) == Some("onnx") {
                    let cfg = PathBuf::from(format!("{}.json", p.display()));
                    if cfg.is_file() {
                        model_onnx = Some(p);
                        break;
                    }
                }
            }
        }
        let onnx_path =
            model_onnx.ok_or_else(|| "No Piper .onnx voice found in static/voices/".to_string())?;
        let cfg_path = PathBuf::from(format!("{}.json", onnx_path.display()));
        let sample_rate = fs::read_to_string(&cfg_path)
            .ok()
            .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
            .and_then(|v| v.get("audio")?.get("sample_rate")?.as_i64())
            .unwrap_or(22_050) as i32;

        let _ = media_bridge.audio_out_open(sample_rate);
        let initial_proc = Self::spawn_process(
            &piper_exe,
            &onnx_path,
            &job_guard,
            Arc::clone(&media_bridge),
            Arc::clone(&active_epoch),
        )?;

        let voice_name = onnx_path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "piper_voice".to_string());

        Ok(Self {
            piper_exe,
            onnx_path,
            job_guard,
            media_bridge,
            process: Mutex::new(Some(initial_proc)),
            dirty_barge_in: AtomicBool::new(false),
            voice_name,
            sample_rate,
            active_epoch,
        })
    }

    /// Lock-free `<1 us` barge-in marker: forces a clean Piper respawn before the next clause
    /// so unframed stdout bytes from an interrupted turn can never bleed into the new turn.
    pub fn mark_barge_in(&self) {
        self.dirty_barge_in.store(true, Ordering::Release);
    }

    pub fn synthesize_clause(&self, clause: &str, turn_epoch: u64) -> Result<(), String> {
        if self.active_epoch.load(Ordering::Acquire) != turn_epoch {
            return Ok(());
        }
        let clean: String = clause
            .chars()
            .map(|c| if c == '\n' || c == '\r' { ' ' } else { c })
            .collect();
        let trimmed = clean.trim();
        if trimmed.is_empty() {
            return Ok(());
        }

        let mut guard = self
            .process
            .lock()
            .map_err(|_| "Piper process mutex poisoned".to_string())?;
        if self.dirty_barge_in.swap(false, Ordering::AcqRel) || guard.is_none() {
            if let Some(old) = guard.take() {
                Self::terminate_process(old);
            }
            if self.active_epoch.load(Ordering::Acquire) != turn_epoch {
                return Ok(());
            }
            let fresh = Self::spawn_process(
                &self.piper_exe,
                &self.onnx_path,
                &self.job_guard,
                Arc::clone(&self.media_bridge),
                Arc::clone(&self.active_epoch),
            )?;
            *guard = Some(fresh);
        }

        if let Some(ref mut proc) = *guard {
            proc.write_epoch.store(turn_epoch, Ordering::Release);
            proc.stdin
                .write_all(trimmed.as_bytes())
                .and_then(|()| proc.stdin.write_all(b"\n"))
                .and_then(|()| proc.stdin.flush())
                .map_err(|e| format!("Piper stdin write failed: {e}"))?;
        }
        Ok(())
    }
}

impl Drop for PiperZeroDiskTts {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.process.lock() {
            if let Some(proc) = guard.take() {
                Self::terminate_process(proc);
            }
        }
    }
}

// ============================================================================
// 4. `SAFE_LLM_NEXUS_COMMANDS` SANDBOX & `.mcp` JSON-RPC 2.0 STDIO CLIENT
// ============================================================================

const MAX_NEXUS_SCAN_BYTES: usize = 4096;
const MAX_NEXUS_DEPTH: usize = 8;
const MAX_NEXUS_RESPONSE_CHARS: usize = 400;
const MAX_NEXUS_EVAL_PER_TURN: usize = 4;

#[derive(Clone)]
pub struct NexusLiveContext {
    pub repo_root: Option<PathBuf>,
    pub job_guard: Option<Arc<Win32KillOnCloseJob>>,
    pub history_turns: Vec<(String, String)>,
    pub stt_ready: bool,
    pub mic_enabled: bool,
    pub piper_voice: String,
    pub llama_online: bool,
    pub active_epoch: u64,
}

impl Default for NexusLiveContext {
    fn default() -> Self {
        Self {
            repo_root: None,
            job_guard: None,
            history_turns: Vec::new(),
            stt_ready: false,
            mic_enabled: false,
            piper_voice: "standby".to_string(),
            llama_online: false,
            active_epoch: 0,
        }
    }
}

fn truncate_nexus_response(raw: &str) -> String {
    let collapsed: String = raw
        .chars()
        .map(|c| if c == '\r' || c == '\n' || c == '\t' { ' ' } else { c })
        .collect();
    let trimmed = collapsed.trim();
    if trimmed.chars().count() <= MAX_NEXUS_RESPONSE_CHARS {
        return trimmed.to_string();
    }
    let keep = MAX_NEXUS_RESPONSE_CHARS.saturating_sub(3);
    let mut out: String = trimmed.chars().take(keep).collect();
    out.push_str("...");
    out
}

fn clip_snippet(text: &str, max_chars: usize) -> String {
    let clean: String = text
        .chars()
        .map(|c| if c == '\r' || c == '\n' || c == '\t' { ' ' } else { c })
        .collect();
    let trimmed = clean.trim();
    if trimmed.chars().count() <= max_chars {
        trimmed.to_string()
    } else {
        let mut s: String = trimmed.chars().take(max_chars.saturating_sub(3)).collect();
        s.push_str("...");
        s
    }
}

fn is_nexus_verb(token: &str) -> bool {
    token.len() >= 3
        && token
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '-')
}

/// Extract balanced top-level S-expressions while respecting double quotes, escapes, and depth caps.
fn extract_balanced_sexprs(text: &str) -> Vec<(String, usize)> {
    let bounded = if text.len() > MAX_NEXUS_SCAN_BYTES {
        let end = text
            .char_indices()
            .map(|(i, _)| i)
            .take_while(|&i| i <= MAX_NEXUS_SCAN_BYTES)
            .last()
            .unwrap_or(0);
        &text[..end]
    } else {
        text
    };

    let mut out = Vec::new();
    let chars: Vec<(usize, char)> = bounded.char_indices().collect();
    let mut i = 0usize;

    while i < chars.len() {
        if chars[i].1 != '(' {
            i += 1;
            continue;
        }
        let start_byte = chars[i].0;
        let mut depth = 0usize;
        let mut max_depth = 0usize;
        let mut in_quotes = false;
        let mut escaped = false;
        let mut end_idx: Option<usize> = None;

        let mut j = i;
        while j < chars.len() {
            let ch = chars[j].1;
            if in_quotes {
                if escaped {
                    escaped = false;
                } else if ch == '\\' {
                    escaped = true;
                } else if ch == '"' {
                    in_quotes = false;
                }
            } else {
                match ch {
                    '"' => in_quotes = true,
                    '(' => {
                        depth += 1;
                        max_depth = max_depth.max(depth);
                    }
                    ')' => {
                        depth = depth.saturating_sub(1);
                        if depth == 0 {
                            end_idx = Some(j);
                            break;
                        }
                    }
                    _ => {}
                }
            }
            j += 1;
        }

        if let Some(ej) = end_idx {
            let end_byte = chars[ej].0 + chars[ej].1.len_utf8();
            out.push((bounded[start_byte..end_byte].to_string(), max_depth));
            i = ej + 1;
        } else {
            break;
        }
    }
    out
}

fn find_blocked_nested_verb(inner: &str) -> Option<String> {
    for (sub, _) in extract_balanced_sexprs(inner) {
        let trimmed = sub
            .strip_prefix('(')
            .and_then(|s| s.strip_suffix(')'))
            .unwrap_or("")
            .trim();
        let mut parts = trimmed.splitn(2, char::is_whitespace);
        if let Some(verb) = parts.next() {
            if is_nexus_verb(verb) && !is_safe_nexus_command(verb) {
                return Some(verb.to_string());
            }
            if let Some(rest) = parts.next() {
                if let Some(nested) = find_blocked_nested_verb(rest) {
                    return Some(nested);
                }
            }
        }
    }
    None
}

pub fn evaluate_nexus_l_expressions(text: &str) -> Vec<String> {
    evaluate_nexus_l_expressions_live(text, &NexusLiveContext::default())
}

pub fn evaluate_nexus_l_expressions_live(text: &str, ctx: &NexusLiveContext) -> Vec<String> {
    let mut results = Vec::new();
    let mut evaluated_count = 0usize;

    for (expr, max_depth) in extract_balanced_sexprs(text) {
        if evaluated_count >= MAX_NEXUS_EVAL_PER_TURN {
            results.push(format!(
                "[Nexus-L BLOCKED] Exceeded max {MAX_NEXUS_EVAL_PER_TURN} command evaluations per turn"
            ));
            break;
        }
        if max_depth > MAX_NEXUS_DEPTH {
            evaluated_count += 1;
            results.push(format!(
                "[Nexus-L BLOCKED] Nesting depth {max_depth} exceeds max cap {MAX_NEXUS_DEPTH}"
            ));
            continue;
        }
        let inner = expr
            .strip_prefix('(')
            .and_then(|s| s.strip_suffix(')'))
            .unwrap_or("")
            .trim();
        let mut parts = inner.splitn(2, char::is_whitespace);
        let Some(verb) = parts.next() else {
            continue;
        };
        if !is_nexus_verb(verb) {
            continue;
        }
        evaluated_count += 1;
        let raw_arg = parts.next().unwrap_or("").trim();
        if let Some(blocked_child) = find_blocked_nested_verb(raw_arg) {
            results.push(format!(
                "[Nexus-L BLOCKED] Nested command '{blocked_child}' denied by 10 Laws allowlist"
            ));
            continue;
        }
        let arg = raw_arg
            .strip_prefix('"')
            .and_then(|s| s.strip_suffix('"'))
            .unwrap_or(raw_arg)
            .replace("\\\"", "\"");
        if is_safe_nexus_command(verb) {
            let res = match verb {
                "SYS-STAT" => format!(
                    "[Nexus-L SYS-STAT] Native GPU-Skinned 163-Bone Avatar | llama={} | stt_ready={} | mic={} | piper={} | turns={}/32 | epoch={}",
                    if ctx.llama_online { "online" } else { "standby" },
                    ctx.stt_ready,
                    if ctx.mic_enabled { "on" } else { "off" },
                    ctx.piper_voice,
                    ctx.history_turns.len(),
                    ctx.active_epoch,
                ),
                "LOG" => format!("[Nexus-L LOG] {arg}"),
                "CONTEXT-STATS" => {
                    let total_chars: usize = ctx
                        .history_turns
                        .iter()
                        .map(|(u, a)| u.chars().count() + a.chars().count())
                        .sum();
                    format!(
                        "[Nexus-L CONTEXT-STATS] turns={}/32 | chars={} | epoch={}",
                        ctx.history_turns.len(),
                        total_chars,
                        ctx.active_epoch,
                    )
                }
                "CONTEXT-LIST" => {
                    if ctx.history_turns.is_empty() {
                        "[Nexus-L CONTEXT-LIST] 0 active turns in session window".to_string()
                    } else {
                        let start = ctx.history_turns.len().saturating_sub(6);
                        let items: Vec<String> = ctx.history_turns[start..]
                            .iter()
                            .enumerate()
                            .map(|(i, (u, _))| format!("#{}: {}", start + i + 1, clip_snippet(u, 42)))
                            .collect();
                        format!("[Nexus-L CONTEXT-LIST] {}", items.join(" | "))
                    }
                }
                "MEMORY-SUMMARY" | "MEMORY-RECALL" => {
                    if ctx.history_turns.is_empty() {
                        "[Nexus-L MEMORY-SUMMARY] No prior conversation turns recorded.".to_string()
                    } else {
                        let start = ctx.history_turns.len().saturating_sub(3);
                        let items: Vec<String> = ctx.history_turns[start..]
                            .iter()
                            .enumerate()
                            .map(|(i, (u, a))| {
                                format!(
                                    "T{} U:'{}' A:'{}'",
                                    start + i + 1,
                                    clip_snippet(u, 36),
                                    clip_snippet(a, 44)
                                )
                            })
                            .collect();
                        format!("[Nexus-L {verb}] {}", items.join(" ; "))
                    }
                }
                "MEMORY-SEARCH" | "CONTEXT-SEARCH" => {
                    let q = arg.trim().to_ascii_lowercase();
                    if q.is_empty() {
                        format!("[Nexus-L {verb}] Empty search query")
                    } else {
                        let mut hits = Vec::new();
                        for (idx, (u, a)) in ctx.history_turns.iter().enumerate().rev() {
                            if u.to_ascii_lowercase().contains(&q)
                                || a.to_ascii_lowercase().contains(&q)
                            {
                                hits.push(format!(
                                    "T{}: U='{}' A='{}'",
                                    idx + 1,
                                    clip_snippet(u, 38),
                                    clip_snippet(a, 48)
                                ));
                                if hits.len() >= 3 {
                                    break;
                                }
                            }
                        }
                        if !hits.is_empty() {
                            format!("[Nexus-L {verb}] {} match(es): {}", hits.len(), hits.join(" | "))
                        } else if let (Some(ref root), Some(ref guard)) =
                            (&ctx.repo_root, &ctx.job_guard)
                        {
                            match call_confined_mcp_tool(
                                root,
                                guard,
                                "ids",
                                "ids_search",
                                json!({ "query": arg.trim(), "limit": 3 }),
                            ) {
                                Ok(mcp_out) => format!("[Nexus-L {verb} MCP:ids] {mcp_out}"),
                                Err(_) => format!(
                                    "[Nexus-L {verb}] 0 local turn matches for '{}'",
                                    clip_snippet(arg.trim(), 48)
                                ),
                            }
                        } else {
                            format!(
                                "[Nexus-L {verb}] 0 local turn matches for '{}'",
                                clip_snippet(arg.trim(), 48)
                            )
                        }
                    }
                }
                _ => format!("[Nexus-L {verb}] OK ({arg})"),
            };
            results.push(truncate_nexus_response(&res));
        } else {
            results.push(format!(
                "[Nexus-L BLOCKED] Command '{verb}' denied by 10 Laws allowlist"
            ));
        }
    }
    results
}

pub fn call_confined_mcp_tool(
    repo_root: &Path,
    job_guard: &Win32KillOnCloseJob,
    server_name: &str,
    tool_name: &str,
    arguments: Value,
) -> Result<String, String> {
    let mcp_root = repo_root
        .join(".mcp")
        .canonicalize()
        .map_err(|e| format!(".mcp root missing: {e}"))?;
    let cfg_path = mcp_root.join("mcp-settings.json");
    let raw_cfg =
        fs::read_to_string(&cfg_path).map_err(|e| format!("Failed reading mcp-settings.json: {e}"))?;
    let cfg: Value =
        serde_json::from_str(&raw_cfg).map_err(|e| format!("Invalid mcp-settings.json: {e}"))?;

    let srv = cfg
        .get("mcpServers")
        .and_then(|s| s.get(server_name))
        .ok_or_else(|| format!("Unknown MCP server: {server_name}"))?;

    let cmd_str = srv
        .get("command")
        .and_then(Value::as_str)
        .unwrap_or("python");
    let exe_name = Path::new(cmd_str)
        .file_name()
        .and_then(|n| n.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    if !matches!(
        exe_name.as_str(),
        "python" | "python.exe" | "python3" | "python3.exe" | "node" | "node.exe"
    ) {
        return Err(format!(
            "Security confinement blocked non-allowlisted MCP executable: {cmd_str}"
        ));
    }
    let args_arr = srv
        .get("args")
        .and_then(Value::as_array)
        .ok_or_else(|| "MCP server missing args".to_string())?;
    let first_script = args_arr
        .first()
        .and_then(Value::as_str)
        .ok_or_else(|| "MCP server missing script path".to_string())?;

    let canon_repo = repo_root
        .canonicalize()
        .map_err(|e| format!("repo root canonicalize failed: {e}"))?;
    let cwd_opt = match srv.get("cwd").and_then(Value::as_str) {
        Some(raw_cwd) => {
            let p = Path::new(raw_cwd);
            let resolved = if p.is_absolute() {
                p.to_path_buf()
            } else {
                repo_root.join(p)
            };
            let canon_cwd = resolved
                .canonicalize()
                .map_err(|e| format!("MCP cwd invalid ({}): {e}", resolved.display()))?;
            if !canon_cwd.starts_with(&mcp_root) && !canon_cwd.starts_with(&canon_repo) {
                return Err(format!(
                    "Security confinement blocked MCP cwd outside repo/.mcp: {}",
                    canon_cwd.display()
                ));
            }
            Some(canon_cwd)
        }
        None => None,
    };
    let candidate_script = if Path::new(first_script).is_absolute() {
        PathBuf::from(first_script)
    } else if let Some(ref c) = cwd_opt {
        c.join(first_script)
    } else {
        repo_root.join(first_script)
    };
    let canon_script = candidate_script
        .canonicalize()
        .map_err(|e| format!("MCP script missing ({}): {e}", candidate_script.display()))?;
    if !canon_script.starts_with(&mcp_root) {
        return Err(format!(
            "Security confinement blocked MCP script outside .mcp: {}",
            canon_script.display()
        ));
    }

    let mut command = Command::new(cmd_str);
    for a in args_arr.iter().filter_map(Value::as_str) {
        command.arg(a);
    }
    if let Some(c) = cwd_opt {
        command.current_dir(c);
    }
    command
        .env("PYTHONUTF8", "1")
        .env("PYTHONIOENCODING", "utf-8")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW);

    let mut child = command
        .spawn()
        .map_err(|e| format!("MCP spawn failed: {e}"))?;
    let _ = job_guard.assign_child(&child);
    let mut stdin = child.stdin.take().ok_or("MCP stdin missing")?;
    let stdout = child.stdout.take().ok_or("MCP stdout missing")?;
    let child_arc = Arc::new(Mutex::new(child));
    let done = Arc::new(AtomicBool::new(false));
    let timed_out = Arc::new(AtomicBool::new(false));

    let wd_child = Arc::clone(&child_arc);
    let wd_done = Arc::clone(&done);
    let wd_timeout = Arc::clone(&timed_out);
    let watchdog = thread::Builder::new()
        .name("mcp-stdio-watchdog".to_string())
        .spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(15);
            while Instant::now() < deadline {
                if wd_done.load(Ordering::Acquire) {
                    return;
                }
                thread::sleep(Duration::from_millis(100));
            }
            if !wd_done.load(Ordering::Acquire) {
                wd_timeout.store(true, Ordering::Release);
                if let Ok(mut c) = wd_child.lock() {
                    let _ = c.kill();
                }
            }
        })
        .ok();

    let result = (|| -> Result<String, String> {
        let mut reader = BufReader::new(stdout);

        let init_req = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": { "name": "impression-avatar-native", "version": "1.3.0" }
            }
        });
        writeln!(stdin, "{init_req}").map_err(|e| e.to_string())?;
        stdin.flush().map_err(|e| e.to_string())?;

        let mut line = String::new();
        while reader.read_line(&mut line).map_err(|e| e.to_string())? > 0 {
            if let Ok(v) = serde_json::from_str::<Value>(line.trim()) {
                if v.get("id").and_then(Value::as_i64) == Some(1) {
                    break;
                }
            }
            line.clear();
        }

        let notif = json!({ "jsonrpc": "2.0", "method": "notifications/initialized", "params": {} });
        let call_req = json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": { "name": tool_name, "arguments": arguments }
        });
        writeln!(stdin, "{notif}").map_err(|e| e.to_string())?;
        writeln!(stdin, "{call_req}").map_err(|e| e.to_string())?;
        stdin.flush().map_err(|e| e.to_string())?;

        line.clear();
        while reader.read_line(&mut line).map_err(|e| e.to_string())? > 0 {
            if let Ok(v) = serde_json::from_str::<Value>(line.trim()) {
                if v.get("id").and_then(Value::as_i64) == Some(2) {
                    return Ok(v.get("result").cloned().unwrap_or(Value::Null).to_string());
                }
            }
            line.clear();
        }
        if timed_out.load(Ordering::Acquire) {
            return Err("MCP tool call timed out after 15s".to_string());
        }
        Err("MCP server closed stdout before tool response".to_string())
    })();

    done.store(true, Ordering::Release);
    drop(stdin);
    if let Ok(mut c) = child_arc.lock() {
        let _ = c.kill();
        let _ = c.wait();
    }
    if let Some(wd) = watchdog {
        let _ = wd.join();
    }
    result
}

// ============================================================================
// 5. LOOPBACK `llama-server.exe` SUPERVISOR & PURE-RUST HTTP/1.1 SSE STREAMER
// ============================================================================

const LLAMA_ADDR: &str = "127.0.0.1:8081";

pub fn is_llama_server_healthy() -> bool {
    let Ok(addr) = LLAMA_ADDR.parse::<SocketAddr>() else {
        return false;
    };
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(350)) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_millis(600)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(600)));
    if stream
        .write_all(b"GET /health HTTP/1.1\r\nHost: 127.0.0.1:8081\r\nConnection: close\r\n\r\n")
        .is_err()
    {
        return false;
    }
    let mut buf = [0u8; 256];
    let Ok(n) = stream.read(&mut buf) else {
        return false;
    };
    let head = String::from_utf8_lossy(&buf[..n]);
    head.contains("200 OK")
}

/// Validates HTTP/1.1 200 status and streams decoded SSE lines (handling both
/// `Transfer-Encoding: chunked` across split chunk boundaries and identity bodies).
pub fn read_http_sse_body<R, F>(reader: &mut R, mut on_line: F) -> Result<(), String>
where
    R: BufRead,
    F: FnMut(&str) -> bool,
{
    let mut status_line = String::new();
    let n = reader
        .read_line(&mut status_line)
        .map_err(|e| format!("HTTP status read failed: {e}"))?;
    if n == 0 {
        return Err("llama-server closed connection before HTTP status".to_string());
    }
    let status_code = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(0);
    if status_code != 200 {
        return Err(format!("llama-server HTTP error: {}", status_line.trim()));
    }

    let mut is_chunked = false;
    let mut header_line = String::new();
    loop {
        header_line.clear();
        let hn = reader
            .read_line(&mut header_line)
            .map_err(|e| format!("HTTP header read failed: {e}"))?;
        if hn == 0 || header_line == "\r\n" || header_line == "\n" {
            break;
        }
        let lower = header_line.to_ascii_lowercase();
        if lower.starts_with("transfer-encoding:") && lower.contains("chunked") {
            is_chunked = true;
        }
    }

    if !is_chunked {
        let mut line = String::new();
        while reader.read_line(&mut line).map_err(|e| e.to_string())? > 0 {
            if !on_line(&line) {
                break;
            }
            line.clear();
        }
        return Ok(());
    }

    let mut line_acc: Vec<u8> = Vec::with_capacity(512);
    let mut size_line = String::new();
    let mut chunk_buf: Vec<u8> = Vec::new();
    let mut crlf = [0u8; 2];

    loop {
        size_line.clear();
        let sn = reader
            .read_line(&mut size_line)
            .map_err(|e| format!("Chunk size read failed: {e}"))?;
        if sn == 0 {
            break;
        }
        let trimmed = size_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let hex_part = trimmed.split(';').next().unwrap_or("").trim();
        let chunk_len = usize::from_str_radix(hex_part, 16)
            .map_err(|_| format!("Malformed HTTP chunk size: {trimmed}"))?;
        if chunk_len == 0 {
            break;
        }
        chunk_buf.resize(chunk_len, 0);
        reader
            .read_exact(&mut chunk_buf)
            .map_err(|e| format!("Chunk body read failed: {e}"))?;
        let _ = reader.read_exact(&mut crlf);

        line_acc.extend_from_slice(&chunk_buf);
        while let Some(nl_pos) = line_acc.iter().position(|&b| b == b'\n') {
            let line_bytes: Vec<u8> = line_acc.drain(..=nl_pos).collect();
            let text = String::from_utf8_lossy(&line_bytes);
            if !on_line(&text) {
                return Ok(());
            }
        }
    }

    if !line_acc.is_empty() {
        let text = String::from_utf8_lossy(&line_acc);
        let _ = on_line(&text);
    }
    Ok(())
}

// ============================================================================
// 6. FULL-DUPLEX STREAMING VAD & WARM LOCAL WHISPER STT WORKER
// ============================================================================

pub enum VadOutcome {
    SpeechOnset,
    UtteranceComplete(Vec<i16>),
}

pub struct StreamingDuplexVad {
    noise_floor: f32,
    in_speech: bool,
    voiced_streak: usize,
    silence_streak: usize,
    pre_roll: VecDeque<[i16; 512]>,
    utterance: Vec<i16>,
    carry: Vec<i16>,
}

impl Default for StreamingDuplexVad {
    fn default() -> Self {
        Self {
            noise_floor: 0.006,
            in_speech: false,
            voiced_streak: 0,
            silence_streak: 0,
            pre_roll: VecDeque::with_capacity(8),
            utterance: Vec::with_capacity(16_000 * 6),
            carry: Vec::with_capacity(1024),
        }
    }
}

impl StreamingDuplexVad {
    pub fn reset(&mut self) {
        self.in_speech = false;
        self.voiced_streak = 0;
        self.silence_streak = 0;
        self.pre_roll.clear();
        self.utterance.clear();
        self.carry.clear();
    }

    pub fn is_in_speech(&self) -> bool {
        self.in_speech
    }

    pub fn current_threshold(&self, speaker_playing: bool, speaker_rms: f32, hardware_aec_active: bool) -> f32 {
        let echo_guard = if speaker_playing && !hardware_aec_active {
            (speaker_rms * 0.85).max(0.032)
        } else {
            0.0
        };
        (self.noise_floor * 3.1).max(0.014).max(echo_guard)
    }

    pub fn feed_pcm16(
        &mut self,
        samples: &[i16],
        speaker_playing: bool,
        speaker_rms: f32,
        hardware_aec_active: bool,
    ) -> Vec<VadOutcome> {
        self.carry.extend_from_slice(samples);
        let mut events = Vec::new();

        while self.carry.len() >= 512 {
            let mut frame = [0i16; 512];
            frame.copy_from_slice(&self.carry[..512]);
            self.carry.drain(..512);

            let rms = (frame
                .iter()
                .map(|&s| {
                    let v = (s as f32) / 32768.0;
                    v * v
                })
                .sum::<f32>()
                / 512.0)
                .sqrt();

            if !self.in_speech && !speaker_playing {
                self.noise_floor = (self.noise_floor * 0.96 + rms * 0.04).clamp(0.0025, 0.035);
            }

            let threshold = self.current_threshold(speaker_playing, speaker_rms, hardware_aec_active);
            let is_voiced = rms >= threshold;

            if !self.in_speech {
                if self.pre_roll.len() >= 6 {
                    self.pre_roll.pop_front();
                }
                self.pre_roll.push_back(frame);

                if is_voiced {
                    self.voiced_streak += 1;
                    let required_streak = if speaker_playing && !hardware_aec_active { 4 } else { 2 };
                    if self.voiced_streak >= required_streak {
                        self.in_speech = true;
                        self.silence_streak = 0;
                        self.utterance.clear();
                        while let Some(pr) = self.pre_roll.pop_front() {
                            self.utterance.extend_from_slice(&pr);
                        }
                        events.push(VadOutcome::SpeechOnset);
                    }
                } else {
                    self.voiced_streak = 0;
                }
            } else {
                self.utterance.extend_from_slice(&frame);
                if is_voiced {
                    self.silence_streak = 0;
                } else {
                    self.silence_streak += 1;
                }

                // 12 silent frames (~384 ms) or 12s max utterance cap
                if self.silence_streak >= 12 || self.utterance.len() >= 16_000 * 12 {
                    let completed = std::mem::take(&mut self.utterance);
                    self.in_speech = false;
                    self.voiced_streak = 0;
                    self.silence_streak = 0;
                    if completed.len() >= 4_800 {
                        events.push(VadOutcome::UtteranceComplete(completed));
                    }
                }
            }
        }
        events
    }
}

const WHISPER_STDIO_SCRIPT: &str = r#"
import os, sys, json, base64, numpy as np
try:
    from faster_whisper import WhisperModel
except Exception as exc:
    print(json.dumps({"ready": False, "error": f"faster_whisper import failed: {exc}"}), flush=True)
    sys.exit(1)

model = None
chosen_name = None
last_err = ""

# 1. Probe offline cached models first (tiny.en is cached on Kirk's workstation!)
os.environ["HF_HUB_OFFLINE"] = "1"
for candidate in ["tiny.en", "base.en", "tiny", "base", "small.en"]:
    try:
        model = WhisperModel(candidate, device="cpu", compute_type="int8", local_files_only=True)
        chosen_name = candidate
        break
    except Exception as exc:
        last_err = str(exc)

# 2. Online fallback ONLY when explicitly authorized via IMPRESSIONCORE_ALLOW_ONLINE_STT=1
if model is None and os.environ.get("IMPRESSIONCORE_ALLOW_ONLINE_STT") == "1":
    os.environ.pop("HF_HUB_OFFLINE", None)
    for candidate in ["tiny.en", "tiny"]:
        try:
            model = WhisperModel(candidate, device="cpu", compute_type="int8")
            chosen_name = candidate
            break
        except Exception as exc:
            last_err = str(exc)

if model is None:
    hint = "" if os.environ.get("IMPRESSIONCORE_ALLOW_ONLINE_STT") == "1" else " (offline-only; set IMPRESSIONCORE_ALLOW_ONLINE_STT=1 to download)"
    print(json.dumps({"ready": False, "error": f"Whisper model load failed{hint}: {last_err[:120]}"}), flush=True)
    sys.exit(1)

print(json.dumps({"ready": True, "model": chosen_name}), flush=True)
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    try:
        req = json.loads(line)
        if req.get("ping"):
            print(json.dumps({"pong": True, "model": chosen_name}), flush=True)
            continue
        pcm = np.frombuffer(base64.b64decode(req["pcm_b64"]), dtype=np.int16).astype(np.float32) / 32768.0
        segs, _ = model.transcribe(pcm, beam_size=1, vad_filter=False, language="en")
        text = " ".join(s.text for s in segs).strip()
        print(json.dumps({"text": text, "model": chosen_name}), flush=True)
    except Exception as exc:
        print(json.dumps({"text": "", "error": str(exc)[:160]}), flush=True)
"#;

fn b64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((triple >> 6) & 0x3F) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(triple & 0x3F) as usize] as char
        } else {
            '='
        });
    }
    out
}

// ============================================================================
// 7. HIGH-LEVEL FULL-DUPLEX ORCHESTRATOR FOR `impression-avatar.exe`
// ============================================================================

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VoiceCaptureMode {
    HandsFreeVad,
    PushToTalk,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VoicePipelineStage {
    MicOff,
    WarmingStt,
    ListeningReady,
    HearingSpeech,
    Transcribing,
    ThinkingLlm,
    SpeakingTts,
}

impl VoicePipelineStage {
    pub fn badge_label(self) -> &'static str {
        match self {
            Self::MicOff => "MIC OFF",
            Self::WarmingStt => "WARMING STT (tiny.en)...",
            Self::ListeningReady => "LISTENING — SPEAK NOW",
            Self::HearingSpeech => "HEARING YOU...",
            Self::Transcribing => "TRANSCRIBING SPEECH...",
            Self::ThinkingLlm => "THINKING (Qwen3-1.7B)...",
            Self::SpeakingTts => "SPEAKING (Piper WASAPI)",
        }
    }
}

#[derive(Clone, Debug)]
pub enum DuplexUiEvent {
    LlmStatus(String),
    SttStatus { ready: bool, label: String },
    SttEmptyUtterance,
    UserTranscript(String),
    AssistantTurnStart { turn_id: u64 },
    AssistantDelta { turn_id: u64, delta: String },
    ClauseSpoken { turn_id: u64, clause: String },
    TurnComplete { turn_id: u64, ttft_ms: u64, full_text: String },
    BargeIn { reason: String },
    ToolNotice(String),
    Error(String),
}

enum SttWorkerCmd {
    Warmup,
    Transcribe(Vec<i16>),
}

pub struct DuplexOrchestrator {
    repo_root: PathBuf,
    job_guard: Arc<Win32KillOnCloseJob>,
    media_bridge: Option<Arc<MediaOrtBridge>>,
    piper: Option<Arc<PiperZeroDiskTts>>,
    llama_child: Arc<Mutex<Option<Child>>>,
    llama_booting: Arc<AtomicBool>,
    active_epoch: Arc<AtomicU64>,
    history: Arc<Mutex<Vec<(String, String)>>>,
    ui_tx: mpsc::Sender<DuplexUiEvent>,
    ui_rx: mpsc::Receiver<DuplexUiEvent>,
    stt_tx: Option<mpsc::Sender<SttWorkerCmd>>,
    pub viseme_clock: LiveVisemeClock,
    vad: StreamingDuplexVad,
    ptt_buffer: Vec<i16>,
    pub capture_mode: VoiceCaptureMode,
    pub ptt_held: bool,
    pub selected_mic_index: i32,
    pub active_mic_name: String,
    pub stt_ready: bool,
    pub stt_status_label: String,
    pub transcribing_in_flight: bool,
    pub llm_thinking_in_flight: bool,
    pub duplex_mic_enabled: bool,
    pub live_mic_rms: f32,
    pub smoothed_vu_rms: f32,
    pub live_speaker_rms: f32,
    pub speaker_playing: bool,
}

impl DuplexOrchestrator {
    pub fn new(
        repo_root: PathBuf,
        job_guard: Arc<Win32KillOnCloseJob>,
        media_bridge: Option<Arc<MediaOrtBridge>>,
    ) -> Self {
        let (ui_tx, ui_rx) = mpsc::channel();
        let active_epoch = Arc::new(AtomicU64::new(1));

        let piper = media_bridge.as_ref().and_then(|mb| {
            PiperZeroDiskTts::discover_and_spawn(
                &repo_root,
                Arc::clone(&job_guard),
                Arc::clone(mb),
                Arc::clone(&active_epoch),
            )
            .ok()
            .map(Arc::new)
        });

        let selected_mic_index = media_bridge
            .as_ref()
            .map(|mb| mb.preferred_wasapi_mic_index())
            .unwrap_or(-1);

        let stt_tx = Self::spawn_optional_whisper_worker(
            &repo_root,
            Arc::clone(&job_guard),
            ui_tx.clone(),
        );
        let stt_status_label = if stt_tx.is_some() {
            "STANDBY (faster-whisper tiny.en)".to_string()
        } else {
            "UNAVAILABLE (Python 3.10 not found)".to_string()
        };

        Self {
            repo_root,
            job_guard,
            media_bridge,
            piper,
            llama_child: Arc::new(Mutex::new(None)),
            llama_booting: Arc::new(AtomicBool::new(false)),
            active_epoch,
            history: Arc::new(Mutex::new(Vec::new())),
            ui_tx,
            ui_rx,
            stt_tx,
            viseme_clock: LiveVisemeClock::default(),
            vad: StreamingDuplexVad::default(),
            ptt_buffer: Vec::with_capacity(16_000 * 10),
            capture_mode: VoiceCaptureMode::HandsFreeVad,
            ptt_held: false,
            selected_mic_index,
            active_mic_name: String::new(),
            stt_ready: false,
            stt_status_label,
            transcribing_in_flight: false,
            llm_thinking_in_flight: false,
            duplex_mic_enabled: false,
            live_mic_rms: 0.0,
            smoothed_vu_rms: 0.0,
            live_speaker_rms: 0.0,
            speaker_playing: false,
        }
    }

    fn spawn_optional_whisper_worker(
        repo_root: &Path,
        job_guard: Arc<Win32KillOnCloseJob>,
        ui_tx: mpsc::Sender<DuplexUiEvent>,
    ) -> Option<mpsc::Sender<SttWorkerCmd>> {
        let py_candidates = [
            repo_root.join(".venv310").join("Scripts").join("python.exe"),
            PathBuf::from(r"G:\Program Files\Python310\python.exe"),
        ];
        let py_exe = py_candidates.into_iter().find(|p| p.is_file())?;

        let (tx, rx) = mpsc::channel::<SttWorkerCmd>();
        thread::Builder::new()
            .name("duplex-whisper-stt".to_string())
            .spawn(move || {
                let mut child_opt: Option<(Child, ChildStdin, BufReader<std::process::ChildStdout>)> =
                    None;

                while let Ok(cmd) = rx.recv() {
                    if child_opt.is_none() {
                        let _ = ui_tx.send(DuplexUiEvent::SttStatus {
                            ready: false,
                            label: "Warming faster-whisper (CPU int8)...".to_string(),
                        });
                        match Command::new(&py_exe)
                            .args(["-u", "-c", WHISPER_STDIO_SCRIPT])
                            .stdin(Stdio::piped())
                            .stdout(Stdio::piped())
                            .stderr(Stdio::null())
                            .creation_flags(CREATE_NO_WINDOW)
                            .spawn()
                        {
                            Ok(mut c) => {
                                let _ = job_guard.assign_child(&c);
                                if let (Some(sin), Some(sout)) = (c.stdin.take(), c.stdout.take()) {
                                    let mut rdr = BufReader::new(sout);
                                    let mut ready_line = String::new();
                                    if rdr.read_line(&mut ready_line).is_ok() {
                                        if let Ok(v) = serde_json::from_str::<Value>(ready_line.trim()) {
                                            if v.get("ready").and_then(Value::as_bool) == Some(true) {
                                                let mname = v
                                                    .get("model")
                                                    .and_then(Value::as_str)
                                                    .unwrap_or("tiny.en");
                                                let _ = ui_tx.send(DuplexUiEvent::SttStatus {
                                                    ready: true,
                                                    label: format!("READY (faster-whisper {mname} · 0 MiB VRAM)"),
                                                });
                                                child_opt = Some((c, sin, rdr));
                                            } else {
                                                let err = v
                                                    .get("error")
                                                    .and_then(Value::as_str)
                                                    .unwrap_or("Whisper startup failed");
                                                let _ = ui_tx.send(DuplexUiEvent::Error(err.to_string()));
                                                let _ = ui_tx.send(DuplexUiEvent::SttStatus {
                                                    ready: false,
                                                    label: format!("ERROR: {err}"),
                                                });
                                                let _ = c.kill();
                                                let _ = c.wait();
                                            }
                                        }
                                    } else {
                                        let _ = c.kill();
                                        let _ = c.wait();
                                    }
                                }
                            }
                            Err(e) => {
                                let _ = ui_tx.send(DuplexUiEvent::Error(format!(
                                    "Failed spawning Whisper Python worker: {e}"
                                )));
                            }
                        }
                    }

                    let samples = match cmd {
                        SttWorkerCmd::Warmup => continue,
                        SttWorkerCmd::Transcribe(s) => s,
                    };

                    if let Some((_c, sin, rdr)) = child_opt.as_mut() {
                        let mut raw_bytes = Vec::with_capacity(samples.len() * 2);
                        for s in samples {
                            raw_bytes.extend_from_slice(&s.to_le_bytes());
                        }
                        let payload = json!({ "pcm_b64": b64_encode(&raw_bytes) });
                        if writeln!(sin, "{payload}").is_ok() && sin.flush().is_ok() {
                            let mut resp_line = String::new();
                            if rdr.read_line(&mut resp_line).is_ok() {
                                if let Ok(v) = serde_json::from_str::<Value>(resp_line.trim()) {
                                    if let Some(err) = v.get("error").and_then(Value::as_str) {
                                        let _ = ui_tx.send(DuplexUiEvent::Error(format!(
                                            "STT error: {err}"
                                        )));
                                    }
                                    let txt = v
                                        .get("text")
                                        .and_then(Value::as_str)
                                        .unwrap_or("")
                                        .trim();
                                    if txt.len() >= 2 {
                                        let _ = ui_tx.send(DuplexUiEvent::UserTranscript(
                                            txt.to_string(),
                                        ));
                                    } else {
                                        let _ = ui_tx.send(DuplexUiEvent::SttEmptyUtterance);
                                    }
                                }
                            }
                        }
                    } else {
                        let _ = ui_tx.send(DuplexUiEvent::SttEmptyUtterance);
                    }
                }
                if let Some((mut c, _, _)) = child_opt {
                    let _ = c.kill();
                    let _ = c.wait();
                }
            })
            .ok()?;
        Some(tx)
    }

    pub fn warmup_whisper_async(&self) {
        if let Some(ref tx) = self.stt_tx {
            let _ = tx.send(SttWorkerCmd::Warmup);
        }
    }

    pub fn piper_voice_label(&self) -> String {
        self.piper
            .as_ref()
            .map(|p| format!("{} ({} Hz raw PCM)", p.voice_name, p.sample_rate))
            .unwrap_or_else(|| "unavailable".to_string())
    }

    pub fn speak_direct_test_phrase(&mut self, phrase: &str) {
        let clean = phrase.trim();
        if clean.is_empty() {
            return;
        }
        let epoch = self.active_epoch.fetch_add(1, Ordering::AcqRel) + 1;
        if let Some(ref p) = self.piper {
            p.mark_barge_in();
        }
        if let Some(ref mb) = self.media_bridge {
            mb.audio_out_flush_barge_in();
        }
        self.viseme_clock.flush();
        if let Some(ref p) = self.piper {
            if let Err(e) = p.synthesize_clause(clean, epoch) {
                let _ = self.ui_tx.send(DuplexUiEvent::Error(e));
                return;
            }
            let _ = self.ui_tx.send(DuplexUiEvent::ClauseSpoken {
                turn_id: epoch,
                clause: clean.to_string(),
            });
        }
    }

    pub fn current_vad_threshold(&self, hardware_aec: bool) -> f32 {
        self.vad
            .current_threshold(self.speaker_playing, self.live_speaker_rms, hardware_aec)
    }

    pub fn pipeline_stage(&self) -> VoicePipelineStage {
        if self.speaker_playing {
            VoicePipelineStage::SpeakingTts
        } else if self.llm_thinking_in_flight {
            VoicePipelineStage::ThinkingLlm
        } else if self.transcribing_in_flight {
            VoicePipelineStage::Transcribing
        } else if !self.duplex_mic_enabled {
            VoicePipelineStage::MicOff
        } else if !self.stt_ready {
            VoicePipelineStage::WarmingStt
        } else if self.ptt_held || self.vad.is_in_speech() {
            VoicePipelineStage::HearingSpeech
        } else {
            VoicePipelineStage::ListeningReady
        }
    }

    pub fn set_duplex_mic_enabled(
        &mut self,
        enabled: bool,
        device_index: i32,
        job_guard: &Win32KillOnCloseJob,
    ) -> Result<(), String> {
        self.vad.reset();
        self.ptt_buffer.clear();
        self.ptt_held = false;
        self.selected_mic_index = device_index;

        if enabled {
            if let Some(ref mb) = self.media_bridge {
                mb.wasapi_mic_open_device(device_index, 16_000)
                    .map_err(|rc| format!("WASAPI mic open failed (0x{:08X})", rc as u32))?;
                self.active_mic_name = mb.wasapi_active_mic_name();
            }
            self.duplex_mic_enabled = true;
            // Eagerly warm both faster-whisper tiny.en (CPU) and llama-server (CUDA) so spoken turns respond fast!
            self.warmup_whisper_async();
            self.ensure_llama_server_async(job_guard);
        } else {
            if let Some(ref mb) = self.media_bridge {
                mb.wasapi_mic_close();
            }
            self.duplex_mic_enabled = false;
            self.active_mic_name.clear();
            self.live_mic_rms = 0.0;
            self.smoothed_vu_rms = 0.0;
        }
        Ok(())
    }

    pub fn set_ptt_held(&mut self, held: bool) {
        if self.capture_mode != VoiceCaptureMode::PushToTalk || !self.duplex_mic_enabled {
            self.ptt_held = false;
            return;
        }
        if held && !self.ptt_held {
            self.ptt_held = true;
            self.ptt_buffer.clear();
            if self.speaker_playing {
                self.trigger_barge_in("push_to_talk_pressed");
            }
        } else if !held && self.ptt_held {
            self.ptt_held = false;
            let completed = std::mem::take(&mut self.ptt_buffer);
            if completed.len() >= 3_200 {
                if let Some(ref tx) = self.stt_tx {
                    self.transcribing_in_flight = true;
                    let _ = tx.send(SttWorkerCmd::Transcribe(completed));
                }
            }
        }
    }

    /// Immediate `<2 ms` Full-Duplex Barge-In: aborts active LLM SSE stream, drops in-flight Piper PCM, flushes WASAPI speaker buffer, and resets visemes.
    pub fn trigger_barge_in(&mut self, reason: &str) {
        self.active_epoch.fetch_add(1, Ordering::AcqRel);
        if let Some(ref p) = self.piper {
            p.mark_barge_in();
        }
        if let Some(ref mb) = self.media_bridge {
            mb.audio_out_flush_barge_in();
        }
        self.viseme_clock.flush();
        self.speaker_playing = false;
        self.llm_thinking_in_flight = false;
        self.live_speaker_rms = 0.0;
        let _ = self.ui_tx.send(DuplexUiEvent::BargeIn {
            reason: reason.to_string(),
        });
    }

    pub fn ingest_mic_pcm16(&mut self, pcm16: &[i16], mic_rms: f32, hardware_aec: bool) {
        self.live_mic_rms = mic_rms;
        if mic_rms > self.smoothed_vu_rms {
            self.smoothed_vu_rms = self.smoothed_vu_rms * 0.30 + mic_rms * 0.70;
        } else {
            self.smoothed_vu_rms = (self.smoothed_vu_rms * 0.90 + mic_rms * 0.10).max(mic_rms);
        }
        if !self.duplex_mic_enabled || pcm16.is_empty() {
            return;
        }

        if self.capture_mode == VoiceCaptureMode::PushToTalk {
            if self.ptt_held && self.ptt_buffer.len() < 16_000 * 25 {
                self.ptt_buffer.extend_from_slice(pcm16);
            }
            return;
        }

        let outcomes = self.vad.feed_pcm16(
            pcm16,
            self.speaker_playing,
            self.live_speaker_rms,
            hardware_aec,
        );
        for outcome in outcomes {
            match outcome {
                VadOutcome::SpeechOnset => {
                    if self.speaker_playing {
                        self.trigger_barge_in("user_speech_onset_vad");
                    }
                }
                VadOutcome::UtteranceComplete(utterance) => {
                    if let Some(ref tx) = self.stt_tx {
                        self.transcribing_in_flight = true;
                        let _ = tx.send(SttWorkerCmd::Transcribe(utterance));
                    }
                }
            }
        }
    }

    pub fn ensure_llama_server_async(&self, job_guard: &Win32KillOnCloseJob) {
        if is_llama_server_healthy() || self.llama_booting.swap(true, Ordering::AcqRel) {
            return;
        }
        let llama_exe = self
            .repo_root
            .join("bin")
            .join("llama")
            .join("llama-server.exe");
        let model_gguf = self.repo_root.join("models").join("Qwen3-1.7B-Q4_K_M.gguf");
        if !llama_exe.is_file() || !model_gguf.is_file() {
            self.llama_booting.store(false, Ordering::Release);
            let _ = self.ui_tx.send(DuplexUiEvent::Error(
                "llama-server.exe or Qwen3-1.7B-Q4_K_M.gguf missing".to_string(),
            ));
            return;
        }

        match Command::new(&llama_exe)
            .args([
                "--model",
                &model_gguf.to_string_lossy(),
                "--host",
                "127.0.0.1",
                "--port",
                "8081",
                "--ctx-size",
                "4096",
                "--parallel",
                "1",
                "--cache-type-k",
                "q8_0",
                "--cache-type-v",
                "q8_0",
                "--n-gpu-layers",
                "99",
                "--jinja",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
        {
            Ok(child) => {
                let _ = job_guard.assign_child(&child);
                if let Ok(mut guard) = self.llama_child.lock() {
                    *guard = Some(child);
                }
                let tx = self.ui_tx.clone();
                let boot_flag = Arc::clone(&self.llama_booting);
                thread::spawn(move || {
                    let _ = tx.send(DuplexUiEvent::LlmStatus(
                        "Warming Qwen3-1.7B-Q4_K_M on GTX 1050 Ti...".to_string(),
                    ));
                    let deadline = Instant::now() + Duration::from_secs(30);
                    while Instant::now() < deadline {
                        if is_llama_server_healthy() {
                            boot_flag.store(false, Ordering::Release);
                            let _ = tx.send(DuplexUiEvent::LlmStatus(
                                "ONLINE (127.0.0.1:8081 · Qwen3-1.7B Q4_K_M)".to_string(),
                            ));
                            return;
                        }
                        thread::sleep(Duration::from_millis(350));
                    }
                    boot_flag.store(false, Ordering::Release);
                    let _ = tx.send(DuplexUiEvent::Error(
                        "llama-server health timeout after 30s".to_string(),
                    ));
                });
            }
            Err(e) => {
                self.llama_booting.store(false, Ordering::Release);
                let _ = self
                    .ui_tx
                    .send(DuplexUiEvent::Error(format!("llama-server spawn error: {e}")));
            }
        }
    }

    pub fn submit_user_turn(&mut self, prompt: &str, job_guard: &Win32KillOnCloseJob) {
        let clean_prompt = prompt.trim().to_string();
        if clean_prompt.is_empty() {
            return;
        }

        // Barge-in any previous assistant speech before starting new turn
        let turn_epoch = self.active_epoch.fetch_add(1, Ordering::AcqRel) + 1;
        if let Some(ref p) = self.piper {
            p.mark_barge_in();
        }
        if let Some(ref mb) = self.media_bridge {
            mb.audio_out_flush_barge_in();
        }
        self.viseme_clock.flush();
        self.llm_thinking_in_flight = true;

        if !is_llama_server_healthy() {
            self.ensure_llama_server_async(job_guard);
        }

        let tx = self.ui_tx.clone();
        let active_ep = Arc::clone(&self.active_epoch);
        let piper_opt = self.piper.as_ref().map(Arc::clone);
        let hist_arc = Arc::clone(&self.history);
        let nexus_repo_root = self.repo_root.clone();
        let nexus_job_guard = Arc::clone(&self.job_guard);
        let nexus_stt_ready = self.stt_ready;
        let nexus_mic_enabled = self.duplex_mic_enabled;
        let nexus_piper_voice = self.piper_voice_label();

        thread::Builder::new()
            .name(format!("llm-sse-turn-{turn_epoch}"))
            .spawn(move || {
                // Wait up to 25s if llama-server is finishing cold boot
                let boot_deadline = Instant::now() + Duration::from_secs(25);
                while !is_llama_server_healthy() {
                    if active_ep.load(Ordering::Acquire) != turn_epoch {
                        return;
                    }
                    if Instant::now() >= boot_deadline {
                        let _ = tx.send(DuplexUiEvent::Error(
                            "Local llama-server (127.0.0.1:8081) is not ready.".to_string(),
                        ));
                        return;
                    }
                    thread::sleep(Duration::from_millis(250));
                }

                let _ = tx.send(DuplexUiEvent::AssistantTurnStart { turn_id: turn_epoch });

                let mut messages = vec![json!({
                    "role": "system",
                    "content": "You are ImpressionCore, Kirk LaSalle's sovereign full-duplex living avatar aligned with the 10 Laws. Keep spoken answers concise, clear, and direct (1 to 3 sentences unless asked for detail)."
                })];
                if let Ok(h) = hist_arc.lock() {
                    let start = h.len().saturating_sub(8);
                    for (u, a) in &h[start..] {
                        messages.push(json!({ "role": "user", "content": u }));
                        messages.push(json!({ "role": "assistant", "content": a }));
                    }
                }
                messages.push(json!({ "role": "user", "content": clean_prompt }));

                let body_str = json!({
                    "messages": messages,
                    "stream": true,
                    "cache_prompt": true,
                    "temperature": 0.65,
                    "max_tokens": 320,
                    "chat_template_kwargs": { "enable_thinking": false }
                })
                .to_string();

                let Ok(addr) = LLAMA_ADDR.parse::<SocketAddr>() else {
                    return;
                };
                let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_secs(3))
                else {
                    let _ = tx.send(DuplexUiEvent::Error(
                        "Failed connecting to 127.0.0.1:8081".to_string(),
                    ));
                    return;
                };
                let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));

                let req_head = format!(
                    "POST /v1/chat/completions HTTP/1.1\r\nHost: 127.0.0.1:8081\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body_str.len()
                );
                let t0 = Instant::now();
                if stream
                    .write_all(req_head.as_bytes())
                    .and_then(|()| stream.write_all(body_str.as_bytes()))
                    .is_err()
                {
                    let _ = tx.send(DuplexUiEvent::Error("HTTP request write failed".to_string()));
                    return;
                }

                let reader_stream = match stream.try_clone() {
                    Ok(s) => s,
                    Err(_) => return,
                };
                let mut reader = BufReader::new(reader_stream);
                let mut think_filter = ThinkingTagFilter::default();
                let mut splitter = ClauseSplitter::default();
                let mut full_reply = String::new();
                let mut ttft_ms: Option<u64> = None;
                let mut barge_aborted = false;

                let sse_res = read_http_sse_body(&mut reader, |line| {
                    if active_ep.load(Ordering::Acquire) != turn_epoch {
                        let _ = stream.shutdown(Shutdown::Both);
                        barge_aborted = true;
                        return false;
                    }
                    let trimmed = line.trim();
                    if let Some(rest) = trimmed.strip_prefix("data:") {
                        let payload = rest.trim();
                        if payload == "[DONE]" {
                            return false;
                        }
                        if let Ok(v) = serde_json::from_str::<Value>(payload) {
                            let delta = v
                                .get("choices")
                                .and_then(Value::as_array)
                                .and_then(|c| c.first())
                                .and_then(|c0| c0.get("delta"))
                                .and_then(|d| d.get("content"))
                                .and_then(Value::as_str)
                                .unwrap_or("");
                            if !delta.is_empty() {
                                let clean = think_filter.feed(delta);
                                if !clean.is_empty() {
                                    if ttft_ms.is_none() {
                                        ttft_ms = Some(t0.elapsed().as_millis() as u64);
                                    }
                                    full_reply.push_str(&clean);
                                    let _ = tx.send(DuplexUiEvent::AssistantDelta {
                                        turn_id: turn_epoch,
                                        delta: clean.clone(),
                                    });
                                    for clause in splitter.push(&clean) {
                                        if active_ep.load(Ordering::Acquire) != turn_epoch {
                                            let _ = stream.shutdown(Shutdown::Both);
                                            barge_aborted = true;
                                            return false;
                                        }
                                        if let Some(ref p) = piper_opt {
                                            let _ = p.synthesize_clause(&clause, turn_epoch);
                                        }
                                        let _ = tx.send(DuplexUiEvent::ClauseSpoken {
                                            turn_id: turn_epoch,
                                            clause,
                                        });
                                    }
                                }
                            }
                        }
                    }
                    true
                });
                if let Err(err) = sse_res {
                    if !barge_aborted && active_ep.load(Ordering::Acquire) == turn_epoch {
                        let _ = tx.send(DuplexUiEvent::Error(err));
                        return;
                    }
                }
                if barge_aborted || active_ep.load(Ordering::Acquire) != turn_epoch {
                    return;
                }

                let tail = think_filter.flush();
                if !tail.is_empty() {
                    full_reply.push_str(&tail);
                    let _ = tx.send(DuplexUiEvent::AssistantDelta {
                        turn_id: turn_epoch,
                        delta: tail.clone(),
                    });
                    let _ = splitter.push(&tail);
                }
                if let Some(rem) = splitter.flush() {
                    if let Some(ref p) = piper_opt {
                        let _ = p.synthesize_clause(&rem, turn_epoch);
                    }
                    let _ = tx.send(DuplexUiEvent::ClauseSpoken {
                        turn_id: turn_epoch,
                        clause: rem,
                    });
                }

                let hist_snapshot = hist_arc
                    .lock()
                    .map(|h| h.clone())
                    .unwrap_or_default();
                let nexus_ctx = NexusLiveContext {
                    repo_root: Some(nexus_repo_root),
                    job_guard: Some(nexus_job_guard),
                    history_turns: hist_snapshot,
                    stt_ready: nexus_stt_ready,
                    mic_enabled: nexus_mic_enabled,
                    piper_voice: nexus_piper_voice,
                    llama_online: true,
                    active_epoch: turn_epoch,
                };
                for notice in evaluate_nexus_l_expressions_live(&full_reply, &nexus_ctx) {
                    let _ = tx.send(DuplexUiEvent::ToolNotice(notice));
                }

                let trimmed_reply = full_reply.trim().to_string();
                if !trimmed_reply.is_empty() {
                    if let Ok(mut h) = hist_arc.lock() {
                        h.push((clean_prompt, trimmed_reply.clone()));
                        if h.len() > 32 {
                            let excess = h.len() - 32;
                            h.drain(..excess);
                        }
                    }
                }
                let _ = tx.send(DuplexUiEvent::TurnComplete {
                    turn_id: turn_epoch,
                    ttft_ms: ttft_ms.unwrap_or_else(|| t0.elapsed().as_millis() as u64),
                    full_text: trimmed_reply,
                });
            })
            .ok();
    }

    /// Drain UI events and advance WASAPI speaker status + live viseme clock on each 60 Hz frame.
    pub fn poll_frame_step(&mut self, dt_s: f32) -> (Vec<DuplexUiEvent>, &'static str, f32, bool) {
        let mut events = Vec::new();
        while let Ok(ev) = self.ui_rx.try_recv() {
            match &ev {
                DuplexUiEvent::SttStatus { ready, label } => {
                    self.stt_ready = *ready;
                    self.stt_status_label = label.clone();
                }
                DuplexUiEvent::SttEmptyUtterance => {
                    self.transcribing_in_flight = false;
                }
                DuplexUiEvent::UserTranscript(_) => {
                    self.transcribing_in_flight = false;
                }
                DuplexUiEvent::AssistantDelta { .. } => {
                    self.llm_thinking_in_flight = false;
                }
                DuplexUiEvent::ClauseSpoken { clause, .. } => {
                    self.llm_thinking_in_flight = false;
                    self.viseme_clock.push_clause(clause);
                }
                DuplexUiEvent::TurnComplete { .. } | DuplexUiEvent::Error(_) => {
                    self.llm_thinking_in_flight = false;
                }
                _ => {}
            }
            events.push(ev);
        }

        // Gentle visual VU decay on frames between 10ms WASAPI capture packets
        if self.duplex_mic_enabled {
            self.smoothed_vu_rms *= (1.0 - dt_s * 5.5).clamp(0.75, 0.995);
        } else {
            self.smoothed_vu_rms = 0.0;
        }

        if let Some(ref mb) = self.media_bridge {
            let (playing, _queued_ms, rms) = mb.audio_out_status();
            self.speaker_playing = playing;
            self.live_speaker_rms = rms;
        } else {
            self.speaker_playing = false;
            self.live_speaker_rms = 0.0;
        }

        let (viseme, weight, speaking) =
            self.viseme_clock
                .step(dt_s, self.speaker_playing, self.live_speaker_rms);
        (events, viseme, weight, speaking)
    }
}

impl Drop for DuplexOrchestrator {
    fn drop(&mut self) {
        if let Some(ref mb) = self.media_bridge {
            mb.wasapi_mic_close();
            mb.audio_out_close();
        }
        if let Ok(mut guard) = self.llama_child.lock() {
            if let Some(mut c) = guard.take() {
                let _ = c.kill();
                let _ = c.wait();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thinking_filter_strips_think_tags_across_stream_chunks() {
        let mut filt = ThinkingTagFilter::default();
        let mut out = String::new();
        for chunk in ["<thi", "nk>internal plan</th", "ink>Hello ", "Kirk!"] {
            out.push_str(&filt.feed(chunk));
        }
        out.push_str(&filt.flush());
        assert_eq!(out, "Hello Kirk!");
    }

    #[test]
    fn clause_splitter_emits_sentences_incrementally() {
        let mut sp = ClauseSplitter::default();
        let c1 = sp.push("ImpressionCore native avatar online. Ready for ");
        assert_eq!(c1, vec!["ImpressionCore native avatar online."]);
        assert!(sp.push("full duplex speech").is_empty());
        assert_eq!(sp.flush().as_deref(), Some("Ready for full duplex speech"));
    }

    #[test]
    fn nexus_l_sandbox_allows_safe_verbs_and_blocks_unsafe() {
        let notices = evaluate_nexus_l_expressions(r#"Status ok (SYS-STAT) (FILE-WRITE "bad")"#);
        assert_eq!(notices.len(), 2);
        assert!(notices[0].contains("SYS-STAT"));
        assert!(notices[1].contains("BLOCKED"));
    }

    #[test]
    fn nexus_l_balanced_parser_preserves_nested_parens_and_blocks_deep_or_nested_unsafe() {
        let notices = evaluate_nexus_l_expressions(
            r#"(LOG "keep (nested) \"quotes\"") (LOG (FILE-WRITE "sneaky")) ((((((((((SYS-STAT))))))))))"#,
        );
        assert_eq!(notices.len(), 3);
        assert!(notices[0].contains("keep (nested) \"quotes\""));
        assert!(notices[1].contains("BLOCKED") && notices[1].contains("FILE-WRITE"));
        assert!(notices[2].contains("BLOCKED") && notices[2].contains("Nesting depth"));
    }

    #[test]
    fn nexus_l_live_dispatch_reads_history_and_enforces_response_and_count_budgets() {
        let ctx = NexusLiveContext {
            repo_root: None,
            job_guard: None,
            history_turns: vec![
                (
                    "Check GPU skinning performance".to_string(),
                    "163-bone WGSL skinning is running at 60 FPS.".to_string(),
                ),
                (
                    "Verify DPAPI virtual ID vault".to_string(),
                    "AES-256-GCM vault verified did:key:z6MkTest.".to_string(),
                ),
            ],
            stt_ready: true,
            mic_enabled: true,
            piper_voice: "en_US-lessac-medium (22050 Hz raw PCM)".to_string(),
            llama_online: true,
            active_epoch: 7,
        };
        let notices = evaluate_nexus_l_expressions_live(
            r#"(SYS-STAT) (CONTEXT-STATS) (MEMORY-SEARCH "WGSL") (CONTEXT-LIST)"#,
            &ctx,
        );
        assert_eq!(notices.len(), 4);
        assert!(notices[0].contains("llama=online") && notices[0].contains("turns=2/32"));
        assert!(notices[1].contains("turns=2/32") && notices[1].contains("epoch=7"));
        assert!(notices[2].contains("1 match(es)") && notices[2].contains("WGSL"));
        assert!(notices[3].contains("#1:") && notices[3].contains("#2:"));

        // Strict per-turn count cap (max 4 evaluations + 1 cap warning)
        let burst = evaluate_nexus_l_expressions_live(
            "(SYS-STAT) (SYS-STAT) (SYS-STAT) (SYS-STAT) (SYS-STAT)",
            &ctx,
        );
        assert_eq!(burst.len(), 5);
        assert!(burst[4].contains("BLOCKED") && burst[4].contains("max 4"));

        // Strict 400-char response truncation cap
        let huge = format!(r#"(LOG "{}")"#, "A".repeat(900));
        let capped = evaluate_nexus_l_expressions_live(&huge, &ctx);
        assert_eq!(capped.len(), 1);
        assert!(capped[0].chars().count() <= MAX_NEXUS_RESPONSE_CHARS);
        assert!(capped[0].ends_with("..."));
    }

    #[test]
    fn streaming_vad_triggers_barge_in_onset_and_completes_utterance() {
        let mut vad = StreamingDuplexVad::default();
        let silent = vec![0i16; 512 * 4];
        assert!(vad.feed_pcm16(&silent, false, 0.0, true).is_empty());

        let voiced: Vec<i16> = (0..(512 * 14))
            .map(|i| (((i as f32 * 0.15).sin()) * 9000.0) as i16)
            .collect();
        let evs1 = vad.feed_pcm16(&voiced, true, 0.05, true);
        assert!(evs1.iter().any(|e| matches!(e, VadOutcome::SpeechOnset)));

        let trailing_silence = vec![0i16; 512 * 14];
        let evs2 = vad.feed_pcm16(&trailing_silence, false, 0.0, true);
        assert!(evs2
            .iter()
            .any(|e| matches!(e, VadOutcome::UtteranceComplete(_))));
    }

    #[test]
    fn http_sse_reader_decodes_chunked_encoding_across_split_boundaries() {
        let sse1 = "data: {\"choices\":[{\"delta\":{\"content\":\"Hel";
        let sse2 = "lo\"}}]}\n\ndata: [DONE]\n\n";
        let raw = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{}\r\n{:x}\r\n{}\r\n0\r\n\r\n",
            sse1.len(),
            sse1,
            sse2.len(),
            sse2
        );
        let mut cursor = std::io::Cursor::new(raw.into_bytes());
        let mut lines = Vec::new();
        read_http_sse_body(&mut cursor, |line| {
            let trimmed = line.trim();
            if !trimmed.is_empty() {
                lines.push(trimmed.to_string());
            }
            true
        })
        .expect("chunked SSE decode should succeed");
        assert_eq!(lines.len(), 2);
        assert_eq!(
            lines[0],
            "data: {\"choices\":[{\"delta\":{\"content\":\"Hello\"}}]}"
        );
        assert_eq!(lines[1], "data: [DONE]");
    }

    #[test]
    fn http_sse_reader_rejects_non_200_status() {
        let raw = b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\n\r\n";
        let mut cursor = std::io::Cursor::new(&raw[..]);
        let err = read_http_sse_body(&mut cursor, |_| true).unwrap_err();
        assert!(err.contains("503"));
    }
}
