//! Audio playback: decoded PCM goes into a small ring buffer that a cpal output
//! stream drains. The cpal stream lives on its own thread because `cpal::Stream`
//! is not `Send` on every platform.
use crate::stream::Stream;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{mpsc, Arc, Mutex};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use uxplay_sys as ffi;

/// Keep latency bounded: once the buffer exceeds MAX it is cut back to TARGET
/// (oldest first). The hysteresis keeps cuts rare, so they are rarely audible.
const MAX_BUFFER_MS: u32 = 100;
const TARGET_BUFFER_MS: u32 = 50;
/// AirPlay sends -144 dB for mute.
const MUTE_DB: f32 = -100.0;

/// Linear-interpolating stereo resampler (enough for 44.1k/48k voice/music).
pub struct Resampler {
    ratio: f64,
    pos: f64,
    last: [f32; 2],
}

impl Resampler {
    pub fn new(from_hz: u32, to_hz: u32) -> Self {
        Self { ratio: from_hz as f64 / to_hz as f64, pos: 0.0, last: [0.0; 2] }
    }

    /// `input` is interleaved stereo; output is interleaved stereo at the target rate.
    pub fn process(&mut self, input: &[f32], out: &mut Vec<f32>) {
        let frames = input.len() / 2;
        if (self.ratio - 1.0).abs() < f64::EPSILON {
            out.extend_from_slice(&input[..frames * 2]);
            return;
        }
        let frame = |i: isize, last: [f32; 2]| -> [f32; 2] {
            if i < 0 { last } else { [input[i as usize * 2], input[i as usize * 2 + 1]] }
        };
        // pos is relative to the frame before input[0] (= self.last)
        while self.pos < frames as f64 {
            let i = self.pos.floor() as isize - 1;
            let t = (self.pos - self.pos.floor()) as f32;
            let a = frame(i, self.last);
            let b = frame(i + 1, self.last);
            out.push(a[0] + (b[0] - a[0]) * t);
            out.push(a[1] + (b[1] - a[1]) * t);
            self.pos += self.ratio;
        }
        self.pos -= frames as f64;
        if frames > 0 {
            self.last = [input[(frames - 1) * 2], input[(frames - 1) * 2 + 1]];
        }
    }
}

struct Player {
    buf: Arc<Mutex<VecDeque<f32>>>,
    /// (sum of buffered samples at each push, pushes, window start) for latency logging
    depth: Mutex<(u64, u64, Option<std::time::Instant>)>,
    gain: Arc<AtomicU32>,
    rate: u32,
    alive: Arc<AtomicBool>,
    stop: Option<mpsc::Sender<()>>,
}

impl Player {
    fn open(user_gain: Arc<AtomicU32>) -> Result<Self, String> {
        let buf = Arc::new(Mutex::new(VecDeque::<f32>::new()));
        let gain = Arc::new(AtomicU32::new(1.0f32.to_bits()));
        let alive = Arc::new(AtomicBool::new(true));
        let (stop_tx, stop_rx) = mpsc::channel::<()>();
        let (ready_tx, ready_rx) = mpsc::channel::<Result<u32, String>>();
        let (b, g, a) = (buf.clone(), gain.clone(), alive.clone());
        std::thread::Builder::new()
            .name("audio-out".into())
            .spawn(move || {
                let stream = match build_stream(b, g, user_gain, a.clone()) {
                    Ok((s, rate)) => {
                        let _ = ready_tx.send(Ok(rate));
                        s
                    }
                    Err(e) => {
                        let _ = ready_tx.send(Err(e));
                        return;
                    }
                };
                let _ = stop_rx.recv(); // park until the sink is dropped
                drop(stream);
                a.store(false, Ordering::SeqCst);
            })
            .map_err(|e| e.to_string())?;
        let rate = ready_rx.recv().map_err(|e| e.to_string())??;
        Ok(Self { buf, depth: Mutex::default(), gain, rate, alive, stop: Some(stop_tx) })
    }

    fn push(&self, samples: &[f32]) {
        let max = (self.rate * 2 * MAX_BUFFER_MS / 1000) as usize;
        let target = (self.rate * 2 * TARGET_BUFFER_MS / 1000) as usize;
        let mut b = self.buf.lock().unwrap_or_else(|e| e.into_inner());
        b.extend(samples.iter().copied());
        if b.len() > max {
            // keep stereo frames aligned
            let excess = (b.len() - target) & !1;
            b.drain(..excess);
        }
        let buffered = b.len() as u64;
        drop(b);
        let mut d = self.depth.lock().unwrap_or_else(|e| e.into_inner());
        d.0 += buffered;
        d.1 += 1;
        let now = std::time::Instant::now();
        if now.duration_since(*d.2.get_or_insert(now)).as_secs() >= 5 {
            let ms = d.0 as f64 / d.1 as f64 / 2.0 / self.rate as f64 * 1000.0;
            log::info!("latency audio buffer: avg {ms:.0} ms");
            *d = (0, 0, Some(now));
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        if let Some(s) = self.stop.take() {
            let _ = s.send(());
        }
    }
}

fn build_stream(
    buf: Arc<Mutex<VecDeque<f32>>>,
    gain: Arc<AtomicU32>,
    user_gain: Arc<AtomicU32>,
    alive: Arc<AtomicBool>,
) -> Result<(cpal::Stream, u32), String> {
    let dev = cpal::default_host().default_output_device().ok_or("no audio output device")?;
    let cfg = dev.default_output_config().map_err(|e| e.to_string())?;
    let rate = cfg.sample_rate().0;
    let channels = cfg.channels() as usize;
    let stream = dev
        .build_output_stream(
            &cfg.config(),
            move |out: &mut [f32], _| {
                // sender volume (AirPlay slider) times the viewer's volume
                let g = f32::from_bits(gain.load(Ordering::Relaxed))
                    * f32::from_bits(user_gain.load(Ordering::Relaxed));
                let mut b = buf.lock().unwrap_or_else(|e| e.into_inner());
                for frame in out.chunks_mut(channels) {
                    let (l, r) = match (b.pop_front(), b.pop_front()) {
                        (Some(l), Some(r)) => (l * g, r * g),
                        _ => (0.0, 0.0),
                    };
                    for (c, s) in frame.iter_mut().enumerate() {
                        *s = if c % 2 == 0 { l } else { r };
                    }
                }
            },
            move |e| {
                log::warn!("audio output error: {e}");
                alive.store(false, Ordering::SeqCst);
            },
            None,
        )
        .map_err(|e| e.to_string())?;
    stream.play().map_err(|e| e.to_string())?;
    Ok((stream, rate))
}

/// Decoder (AirPlay) or raw PCM (scrcpy) feeding a Player.
pub struct AudioSink {
    decoder: *mut ffi::audio_decoder,
    ct: u8,
    in_rate: u32,
    resampler: Option<Resampler>,
    player: Player,
    scratch: Vec<f32>,
    /// recording tap (pre-volume)
    stream: Arc<Stream>,
}

// SAFETY: the decoder pointer is owned exclusively by this sink and only used via &mut self.
unsafe impl Send for AudioSink {}

impl AudioSink {
    /// AirPlay compression types: 2 = ALAC, 4 = AAC-LC, 8 = AAC-ELD.
    pub fn for_airplay(ct: u8, user_gain: Arc<AtomicU32>, stream: Arc<Stream>) -> Result<Self, String> {
        // SAFETY: create returns an owned decoder or NULL.
        let decoder = unsafe { ffi::audio_decoder_create() };
        if decoder.is_null() {
            return Err("decoder alloc failed".into());
        }
        // SAFETY: decoder is valid.
        if !unsafe { ffi::audio_decoder_set_format(decoder, ct) } {
            // SAFETY: decoder is valid and not used afterwards.
            unsafe { ffi::audio_decoder_destroy(decoder) };
            return Err(format!("unsupported codec type {ct}"));
        }
        Ok(Self { decoder, ct, in_rate: 0, resampler: None, player: Player::open(user_gain)?, scratch: Vec::new(), stream })
    }

    /// Interleaved stereo s16le at `rate` Hz (scrcpy `audio_codec=raw`).
    pub fn for_pcm_s16(rate: u32, user_gain: Arc<AtomicU32>, stream: Arc<Stream>) -> Result<Self, String> {
        Ok(Self {
            decoder: std::ptr::null_mut(),
            ct: 0,
            in_rate: rate,
            resampler: None,
            player: Player::open(user_gain)?,
            scratch: Vec::new(),
            stream,
        })
    }

    pub fn codec_type(&self) -> u8 {
        self.ct
    }

    pub fn is_alive(&self) -> bool {
        self.player.alive.load(Ordering::SeqCst)
    }

    pub fn set_volume_db(&self, db: f32) {
        let g = if db <= MUTE_DB { 0.0 } else { 10f32.powf(db / 20.0).min(1.0) };
        self.player.gain.store(g.to_bits(), Ordering::Relaxed);
    }

    /// Compressed AirPlay packet.
    pub fn push(&mut self, packet: &[u8]) {
        if self.decoder.is_null() {
            return;
        }
        let mut out = ffi::decoded_audio {
            data: std::ptr::null_mut(),
            data_size: 0,
            samples: 0,
            channels: 0,
            sample_rate: 0,
            pts: 0,
        };
        // SAFETY: decoder valid; packet slice valid for the call; out is written by C.
        let ok = unsafe { ffi::audio_decoder_decode(self.decoder, packet.as_ptr(), packet.len(), 0, &mut out) };
        if !ok || out.data.is_null() || out.channels != 2 {
            return;
        }
        // SAFETY: data points to data_size bytes of f32 owned by the decoder until next call.
        let pcm = unsafe { std::slice::from_raw_parts(out.data as *const f32, out.data_size / 4) };
        let pcm = pcm.to_vec();
        self.play(&pcm, out.sample_rate as u32);
    }

    /// Raw interleaved stereo s16le.
    pub fn push_pcm_s16(&mut self, bytes: &[u8]) {
        let pcm: Vec<f32> =
            bytes.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0).collect();
        self.play(&pcm, self.in_rate);
    }

    fn play(&mut self, pcm: &[f32], rate: u32) {
        self.stream.push_audio(pcm, rate);
        if self.resampler.is_none() || self.in_rate != rate {
            self.in_rate = rate;
            self.resampler = Some(Resampler::new(rate, self.player.rate));
        }
        self.scratch.clear();
        if let Some(r) = self.resampler.as_mut() {
            r.process(pcm, &mut self.scratch);
        }
        self.player.push(&self.scratch);
    }
}

impl Drop for AudioSink {
    fn drop(&mut self) {
        if !self.decoder.is_null() {
            // SAFETY: owned decoder, destroyed exactly once.
            unsafe { ffi::audio_decoder_destroy(self.decoder) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_rate_is_passthrough() {
        let mut r = Resampler::new(48000, 48000);
        let mut out = vec![];
        r.process(&[0.1, 0.2, 0.3, 0.4], &mut out);
        assert_eq!(out, vec![0.1, 0.2, 0.3, 0.4]);
    }

    #[test]
    fn upsampling_produces_proportional_frames() {
        let mut r = Resampler::new(44100, 48000);
        let input = vec![0.5f32; 441 * 2 * 10]; // 100 ms
        let mut out = vec![];
        r.process(&input, &mut out);
        let frames = out.len() / 2;
        assert!((4790..=4810).contains(&frames), "{frames}");
        // constant signal stays constant after the first interpolated frame
        assert!(out[20..].iter().all(|s| (*s - 0.5).abs() < 1e-6));
    }

    #[test]
    fn chunked_input_matches_rate_over_time() {
        let mut r = Resampler::new(48000, 44100);
        let mut out = vec![];
        for _ in 0..100 {
            r.process(&vec![0.0f32; 480 * 2], &mut out); // 100 x 10ms
        }
        let frames = out.len() / 2;
        assert!((44090..=44110).contains(&frames), "{frames}");
    }
}
