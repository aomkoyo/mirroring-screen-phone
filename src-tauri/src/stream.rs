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

#[derive(Default)]
struct Inner {
    subscribers: Vec<Channel<Response>>,
    last_keyframe: Option<Vec<u8>>,
    first_ts: Option<u64>,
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
            g.last_keyframe = Some(pkt.clone());
        }
        // a failed send means the viewer window closed: drop that subscriber
        g.subscribers.retain(|c| c.send(Response::new(pkt.clone())).is_ok());
    }

    /// New viewers start from the cached keyframe so they never wait for the next IDR.
    pub fn subscribe(&self, ch: Channel<Response>) {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(k) = &g.last_keyframe {
            if ch.send(Response::new(k.clone())).is_err() {
                return;
            }
        }
        g.subscribers.push(ch);
    }

    /// Called on reconnect / resolution change: stale keyframes would confuse the decoder.
    pub fn reset(&self) {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.last_keyframe = None;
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
