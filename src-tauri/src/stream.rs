//! Per-device media hub: fans H.264 packets out to every subscribed viewer.
use std::sync::Mutex;

use tauri::ipc::{Channel, Response};

use crate::h264;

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
    first_ts: Option<u64>,
    /// debug: raw Annex-B dump when MIRROR_DUMP_H264 names a file
    dump: Option<std::fs::File>,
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
        // a failed send means the viewer window closed: drop that subscriber
        g.subscribers.retain(|(_, c)| c.send(Response::new(pkt.clone())).is_ok());
    }

    /// Replays the cached GOP so the new viewer decodes up to "now" before going live.
    pub fn subscribe(&self, ch: Channel<Response>) -> u32 {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.next_id += 1;
        let id = g.next_id;
        if g.gop.iter().all(|p| ch.send(Response::new(p.clone())).is_ok()) {
            g.subscribers.push((id, ch));
        }
        id
    }

    pub fn unsubscribe(&self, id: u32) {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.subscribers.retain(|(i, _)| *i != id);
    }

    /// Called on reconnect / resolution change: stale frames would confuse the decoder.
    pub fn reset(&self) {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.gop.clear();
        g.gop_bytes = 0;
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
