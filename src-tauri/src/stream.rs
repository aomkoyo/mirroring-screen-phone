//! Per-device media hub: fans H.264 packets out to every subscribed viewer.
use std::sync::Mutex;

use tauri::ipc::{Channel, Response};

use crate::h264;
use crate::recorder::Recorder;

const HEADER_LEN: usize = 18;
pub const FLAG_KEY: u8 = 1;

/// Wire format sent to the webview (one ArrayBuffer per packet):
/// [0] kind (0 = H.264 Annex-B) | [1..9] timestamp µs LE | [9] flags |
/// [10..18] hand-off time (unix µs) | payload.
/// The hand-off time lets the viewer measure IPC + decode + paint latency.
pub fn encode_packet(ts_us: u64, key: bool, sent_us: u64, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(HEADER_LEN + payload.len());
    out.push(0);
    out.extend_from_slice(&ts_us.to_le_bytes());
    out.push(if key { FLAG_KEY } else { 0 });
    out.extend_from_slice(&sent_us.to_le_bytes());
    out.extend_from_slice(payload);
    out
}

pub fn unix_us() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_micros() as u64)
}

/// AirPlay sends one IDR per session, so a late viewer needs the keyframe *and*
/// every delta since; anything less leaves the decoder with missing references.
/// shortcut: past this cap late joiners get a corrupt picture until the next IDR.
const MAX_GOP_BYTES: usize = 64 * 1024 * 1024;

#[derive(Default)]
struct Inner {
    subscribers: Vec<(u32, Channel<Response>)>,
    next_id: u32,
    /// keyframe followed by all later packets (already encoded for the wire)
    gop: Vec<Vec<u8>>,
    gop_bytes: usize,
    /// warned about overflow since the last keyframe
    gop_warned: bool,
    /// the cache lost frames since the keyframe: a late viewer cannot decode cleanly
    gop_broken: bool,
    first_ts: Option<u64>,
    /// debug: raw Annex-B dump when MIRROR_DUMP_H264 names a file
    dump: Option<std::fs::File>,
    recorder: Option<Recorder>,
}

impl Inner {
    /// Runs a recorder write; a failed write (disk full, file gone) ends the recording.
    fn record(&mut self, f: impl FnOnce(&mut Recorder) -> std::io::Result<()>) {
        let Some(r) = self.recorder.as_mut() else { return };
        if let Err(e) = f(r) {
            log::warn!("recording stopped: {e}");
            if let Some(r) = self.recorder.take() {
                let _ = r.finish();
            }
        }
    }
}

#[derive(Default)]
pub struct Stream {
    inner: Mutex<Inner>,
}

impl Stream {
    /// `ts_ns` is any monotonic nanosecond clock; it is rebased to start at 0.
    pub fn push_video(&self, ts_ns: u64, payload: &[u8]) {
        let key = h264::is_keyframe(payload);
        // SPS only travels with keyframes; declare "no reordering" so GPU decoders
        // output each frame immediately (~40 ms -> a few ms on Chromium's D3D11 path)
        let patched = if key { crate::sps::patch_annexb(payload) } else { None };
        let payload = patched.as_deref().unwrap_or(payload);
        let sent = unix_us();
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let first = *g.first_ts.get_or_insert(ts_ns);
        let pkt = encode_packet(ts_ns.saturating_sub(first) / 1000, key, sent, payload);
        if key {
            g.gop.clear();
            g.gop_bytes = 0;
            g.gop_warned = false;
            g.gop_broken = false;
        }
        if !g.gop.is_empty() {
            if g.gop_bytes + pkt.len() > MAX_GOP_BYTES {
                if !std::mem::replace(&mut g.gop_warned, true) {
                    log::warn!(
                    "GOP cache full ({} packets, {} MB); late viewers will see artifacts until the next keyframe",
                    g.gop.len(),
                    g.gop_bytes / (1024 * 1024)
                    );
                }
                g.gop.truncate(1);
                g.gop_broken = true;
                g.gop_bytes = g.gop[0].len();
            } else {
                g.gop_bytes += pkt.len();
                g.gop.push(pkt.clone());
            }
        } else if key {
            g.gop_bytes = pkt.len();
            g.gop.push(pkt.clone());
        }
        if g.dump.is_none() {
            if let Ok(path) = std::env::var("MIRROR_DUMP_H264") {
                g.dump = std::fs::File::create(path).ok();
            }
        }
        if let Some(f) = g.dump.as_mut() {
            use std::io::Write;
            let _ = f.write_all(payload);
        }
        g.record(|r| r.video(payload, key, false));
        // a failed send means the viewer window closed: drop that subscriber
        g.subscribers.retain(|(_, c)| c.send(Response::new(pkt.clone())).is_ok());
    }

    /// Replays the cached GOP so the new viewer decodes up to "now" before going live.
    /// Returns (subscriber id, replay complete); an incomplete replay decodes with artifacts
    /// until the sender's next keyframe (AirPlay: next mirroring session).
    pub fn subscribe(&self, ch: Channel<Response>) -> (u32, bool) {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.next_id += 1;
        let id = g.next_id;
        if g.gop.iter().all(|p| ch.send(Response::new(p.clone())).is_ok()) {
            g.subscribers.push((id, ch));
        }
        (id, !g.gop_broken)
    }

    pub fn unsubscribe(&self, id: u32) {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.subscribers.retain(|(i, _)| *i != id);
    }

    /// Decoded audio, interleaved stereo f32 (only kept while recording).
    pub fn push_audio(&self, pcm: &[f32], rate: u32) {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.record(|r| r.audio(pcm, rate));
    }

    /// Starts an .mkv recording; the cached GOP goes first so the file starts decodable.
    pub fn start_recording(&self, path: &std::path::Path, width: u32, height: u32) -> Result<(), String> {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if g.recorder.is_some() {
            return Err("already recording".into());
        }
        let mut r = Recorder::create(path, width, height, g.gop.len()).map_err(|e| e.to_string())?;
        for p in &g.gop {
            r.video(&p[HEADER_LEN..], p[9] & FLAG_KEY != 0, true).map_err(|e| e.to_string())?;
        }
        g.recorder = Some(r);
        Ok(())
    }

    /// Finishes the recording; None when nothing was recording.
    pub fn stop_recording(&self) -> Option<Result<std::path::PathBuf, String>> {
        let r = self.inner.lock().unwrap_or_else(|e| e.into_inner()).recorder.take()?;
        Some(r.finish().map_err(|e| e.to_string()))
    }

    pub fn recording_path(&self) -> Option<std::path::PathBuf> {
        let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.recorder.as_ref().map(|r| r.path().to_path_buf())
    }

    /// Called on reconnect / resolution change: stale frames would confuse the decoder.
    pub fn reset(&self) {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.gop.clear();
        g.gop_bytes = 0;
        g.gop_broken = false;
        g.first_ts = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packet_header_layout() {
        let p = encode_packet(0x0102, true, 8, &[9, 9]);
        assert_eq!(p[0], 0);
        assert_eq!(u64::from_le_bytes(p[1..9].try_into().unwrap()), 0x0102);
        assert_eq!(p[9], FLAG_KEY);
        assert_eq!(u64::from_le_bytes(p[10..18].try_into().unwrap()), 8);
        assert_eq!(&p[HEADER_LEN..], &[9, 9]);
    }
}
