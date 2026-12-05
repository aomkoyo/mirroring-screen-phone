//! Per-device media hub: fans H.264 packets out to every subscribed viewer.
use std::sync::Mutex;

use tauri::ipc::{Channel, Response};

use crate::h264;

const HEADER_LEN: usize = 10;
pub const FLAG_KEY: u8 = 1;

/// Wire format sent to the webview (one ArrayBuffer per packet):
/// [0] kind (0 = H.264 Annex-B) | [1..9] timestamp µs LE | [9] flags | payload
pub fn encode_packet(ts_us: u64, key: bool, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(HEADER_LEN + payload.len());
    out.push(0);
    out.extend_from_slice(&ts_us.to_le_bytes());
    out.push(if key { FLAG_KEY } else { 0 });
    out.extend_from_slice(payload);
    out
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
    first_ts: Option<u64>,
    stats: (u32, u32, Option<std::time::Instant>),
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
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let first = *g.first_ts.get_or_insert(ts_ns);
        let pkt = encode_packet(ts_ns.saturating_sub(first) / 1000, key, payload);
        if key {
            g.gop.clear();
            g.gop_bytes = 0;
        }
        if !g.gop.is_empty() || key {
            if g.gop_bytes + pkt.len() <= MAX_GOP_BYTES {
                g.gop_bytes += pkt.len();
                g.gop.push(pkt.clone());
            } else if g.gop.len() > 1 {
                log::warn!("GOP cache full; late viewers will see artifacts until the next keyframe");
                g.gop.truncate(1);
            }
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
        // periodic throughput log (packets, keyframes) for diagnosing stalls
        let now = std::time::Instant::now();
        let since = *g.stats.2.get_or_insert(now);
        g.stats.0 += 1;
        g.stats.1 += key as u32;
        if now.duration_since(since).as_secs() >= 5 {
            log::debug!("video: {} pkts ({} key) in 5s, {} viewers", g.stats.0, g.stats.1, g.subscribers.len());
            g.stats = (0, 0, Some(now));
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
        let p = encode_packet(0x0102, true, &[9, 9]);
        assert_eq!(p[0], 0);
        assert_eq!(u64::from_le_bytes(p[1..9].try_into().unwrap()), 0x0102);
        assert_eq!(p[9], FLAG_KEY);
        assert_eq!(&p[10..], &[9, 9]);
    }
}
