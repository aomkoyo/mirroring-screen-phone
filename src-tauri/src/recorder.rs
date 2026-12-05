//! Records a device to Matroska (.mkv): H.264 copied as-is, audio as 48 kHz s16 PCM.
//!
//! No re-encode and no FFmpeg muxer: a small EBML writer is enough. Clusters are
//! buffered in memory (~2 s) and the segment size, duration and cues are patched
//! in on `finish`, so finished files are seekable. A crash leaves an
//! unknown-length file that players still open from the start.
use std::fs::File;
use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

use crate::audio::Resampler;

pub const AUDIO_RATE: u32 = 48_000;
const CLUSTER_MS: u64 = 2_000;
const VIDEO_TRACK: u8 = 1;
const AUDIO_TRACK: u8 = 2;

fn vint_size(n: u64) -> Vec<u8> {
    let len = (1..=8).find(|&l| n < (1u64 << (7 * l)) - 1).unwrap_or(8);
    let mut v = n.to_be_bytes()[8 - len..].to_vec();
    v[0] |= 0x80 >> (len - 1);
    v
}

fn el(id: &[u8], body: &[u8]) -> Vec<u8> {
    let mut out = id.to_vec();
    out.extend(vint_size(body.len() as u64));
    out.extend_from_slice(body);
    out
}

fn uint(id: &[u8], v: u64) -> Vec<u8> {
    let b = v.to_be_bytes();
    let skip = b.iter().take(7).take_while(|&&x| x == 0).count();
    el(id, &b[skip..])
}

/// Fixed 8-byte uint so it can be patched in place later.
fn uint8(id: &[u8], v: u64) -> Vec<u8> {
    el(id, &v.to_be_bytes())
}

/// Splits Annex-B into NAL units (start codes removed).
fn nals(buf: &[u8]) -> Vec<&[u8]> {
    let starts: Vec<usize> = (0..buf.len().saturating_sub(2))
        .filter(|&i| buf[i] == 0 && buf[i + 1] == 0 && buf[i + 2] == 1)
        .map(|i| i + 3)
        .collect();
    starts
        .iter()
        .enumerate()
        .map(|(k, &s)| {
            let mut end = starts.get(k + 1).map_or(buf.len(), |&n| n - 3);
            while end > s && buf[end - 1] == 0 {
                end -= 1; // trailing zeros / 4-byte start code of the next NAL
            }
            &buf[s..end]
        })
        .filter(|n| !n.is_empty())
        .collect()
}

fn avcc(buf: &[u8]) -> Option<Vec<u8>> {
    let units = nals(buf);
    let sps = units.iter().find(|n| n[0] & 0x1f == 7 && n.len() >= 4)?;
    let pps = units.iter().find(|n| n[0] & 0x1f == 8)?;
    let mut out = vec![1, sps[1], sps[2], sps[3], 0xff, 0xe1];
    out.extend((sps.len() as u16).to_be_bytes());
    out.extend_from_slice(sps);
    out.push(1);
    out.extend((pps.len() as u16).to_be_bytes());
    out.extend_from_slice(pps);
    Some(out)
}

fn length_prefixed(buf: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(buf.len() + 16);
    for n in nals(buf) {
        out.extend((n.len() as u32).to_be_bytes());
        out.extend_from_slice(n);
    }
    out
}

struct Layout {
    segment_size_at: u64,
    segment_data: u64,
    cues_pos_at: u64,
    duration_at: u64,
}

pub struct Recorder {
    path: PathBuf,
    out: BufWriter<File>,
    width: u32,
    height: u32,
    start: Instant,
    layout: Option<Layout>,
    cluster: Vec<u8>,
    cluster_ts: u64,
    cues: Vec<(u64, u64)>,
    last_ts: u64,
    last_video_ts: Option<u64>,
    /// end of the previous audio block (µs): bursts must not overlap
    audio_next_us: u64,
    resampler: Option<(u32, Resampler)>,
    scratch: Vec<f32>,
}

impl Recorder {
    /// `replay_frames`: cached GOP packets that will be fed first (1 ms apart from t = 0);
    /// the live clock starts after them.
    pub fn create(path: &Path, width: u32, height: u32, replay_frames: usize) -> std::io::Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        Ok(Self {
            path: path.to_path_buf(),
            out: BufWriter::new(File::create(path)?),
            width,
            height,
            start: Instant::now() - std::time::Duration::from_millis(replay_frames as u64),
            layout: None,
            cluster: Vec::new(),
            cluster_ts: 0,
            cues: Vec::new(),
            last_ts: 0,
            last_video_ts: None,
            audio_next_us: 0,
            resampler: None,
            scratch: Vec::new(),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn now_ms(&self) -> u64 {
        self.start.elapsed().as_millis() as u64
    }

    /// `replay` marks packets from the cached GOP: they predate the recording, so they are
    /// packed 1 ms apart at the start (decoders need them as references).
    pub fn video(&mut self, annexb: &[u8], key: bool, replay: bool) -> std::io::Result<()> {
        if self.layout.is_none() {
            if !key {
                return Ok(()); // must start on a keyframe
            }
            let Some(private) = avcc(annexb) else { return Ok(()) };
            self.write_header(&private)?;
        }
        let next = self.last_video_ts.map_or(0, |t| t + 1);
        let ts = if replay { next } else { self.now_ms().max(next) }; // strictly increasing
        self.last_video_ts = Some(ts);
        if key || ts >= self.cluster_ts + CLUSTER_MS {
            self.flush_cluster(ts)?;
        }
        self.block(VIDEO_TRACK, ts, key, &length_prefixed(annexb));
        Ok(())
    }

    /// Interleaved stereo f32 at `rate` Hz.
    pub fn audio(&mut self, pcm: &[f32], rate: u32) -> std::io::Result<()> {
        if self.layout.is_none() {
            return Ok(()); // no track header until the first keyframe
        }
        if self.resampler.as_ref().is_none_or(|(r, _)| *r != rate) {
            self.resampler = Some((rate, Resampler::new(rate, AUDIO_RATE)));
        }
        self.scratch.clear();
        if let Some((_, r)) = self.resampler.as_mut() {
            r.process(pcm, &mut self.scratch);
        }
        let bytes: Vec<u8> = self
            .scratch
            .iter()
            .flat_map(|s| ((s.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes())
            .collect();
        let dur_us = (self.scratch.len() / 2) as u64 * 1_000_000 / AUDIO_RATE as u64;
        // samples arrived just now, so they started `dur` earlier; never before the last block ended
        let start_us = (self.start.elapsed().as_micros() as u64).saturating_sub(dur_us).max(self.audio_next_us);
        self.audio_next_us = start_us + dur_us;
        let ts = start_us / 1000;
        if ts >= self.cluster_ts + CLUSTER_MS {
            self.flush_cluster(ts)?;
        }
        self.block(AUDIO_TRACK, ts, true, &bytes);
        Ok(())
    }

    fn block(&mut self, track: u8, ts: u64, key: bool, data: &[u8]) {
        // signed: a block may sit slightly before its cluster's timestamp
        let rel = (ts as i64 - self.cluster_ts as i64).clamp(i16::MIN as i64, i16::MAX as i64) as i16;
        let mut body = vec![0x80 | track];
        body.extend(rel.to_be_bytes());
        body.push(if key { 0x80 } else { 0 });
        body.extend_from_slice(data);
        self.cluster.extend(el(&[0xA3], &body));
        self.last_ts = self.last_ts.max(ts);
    }

    fn flush_cluster(&mut self, next_ts: u64) -> std::io::Result<()> {
        if !self.cluster.is_empty() {
            let layout = self.layout.as_ref().expect("header written before blocks");
            let pos = self.out.stream_position()? - layout.segment_data;
            self.cues.push((self.cluster_ts, pos));
            let mut body = uint(&[0xE7], self.cluster_ts);
            body.append(&mut self.cluster);
            self.out.write_all(&el(&[0x1F, 0x43, 0xB6, 0x75], &body))?;
        }
        self.cluster_ts = next_ts.max(self.cluster_ts);
        Ok(())
    }

    fn write_header(&mut self, avcc: &[u8]) -> std::io::Result<()> {
        let ebml = [
            uint(&[0x42, 0x86], 1),
            uint(&[0x42, 0xF7], 1),
            uint(&[0x42, 0xF2], 4),
            uint(&[0x42, 0xF3], 8),
            el(&[0x42, 0x82], b"matroska"),
            uint(&[0x42, 0x87], 4),
            uint(&[0x42, 0x85], 2),
        ]
        .concat();
        self.out.write_all(&el(&[0x1A, 0x45, 0xDF, 0xA3], &ebml))?;
        self.out.write_all(&[0x18, 0x53, 0x80, 0x67])?;
        let segment_size_at = self.out.stream_position()?;
        self.out.write_all(&[0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF])?; // unknown until finish
        let segment_data = self.out.stream_position()?;

        let seek = [el(&[0x53, 0xAB], &[0x1C, 0x53, 0xBB, 0x6B]), uint8(&[0x53, 0xAC], 0)].concat();
        let seek_head = el(&[0x11, 0x4D, 0x9B, 0x74], &el(&[0x4D, 0xBB], &seek));
        // SeekPosition payload is the last 8 bytes of the SeekHead
        let cues_pos_at = segment_data + seek_head.len() as u64 - 8;
        self.out.write_all(&seek_head)?;

        let info = [
            uint(&[0x2A, 0xD7, 0xB1], 1_000_000),
            el(&[0x4D, 0x80], b"mirroring-screen-phone"),
            el(&[0x57, 0x41], b"mirroring-screen-phone"),
            el(&[0x44, 0x89], &0f64.to_be_bytes()),
        ]
        .concat();
        let info_el = el(&[0x15, 0x49, 0xA9, 0x66], &info);
        let duration_at = self.out.stream_position()? + info_el.len() as u64 - 8;
        self.out.write_all(&info_el)?;

        let video = [
            uint(&[0xD7], VIDEO_TRACK as u64),
            uint(&[0x73, 0xC5], VIDEO_TRACK as u64),
            uint(&[0x83], 1),
            el(&[0x86], b"V_MPEG4/ISO/AVC"),
            el(&[0x63, 0xA2], avcc),
            el(&[0xE0], &[uint(&[0xB0], self.width as u64), uint(&[0xBA], self.height as u64)].concat()),
        ]
        .concat();
        let audio = [
            uint(&[0xD7], AUDIO_TRACK as u64),
            uint(&[0x73, 0xC5], AUDIO_TRACK as u64),
            uint(&[0x83], 2),
            el(&[0x86], b"A_PCM/INT/LIT"),
            el(
                &[0xE1],
                &[el(&[0xB5], &(AUDIO_RATE as f64).to_be_bytes()), uint(&[0x9F], 2), uint(&[0x62, 0x64], 16)]
                    .concat(),
            ),
        ]
        .concat();
        let tracks = [el(&[0xAE], &video), el(&[0xAE], &audio)].concat();
        self.out.write_all(&el(&[0x16, 0x54, 0xAE, 0x6B], &tracks))?;
        self.layout = Some(Layout { segment_size_at, segment_data, cues_pos_at, duration_at });
        Ok(())
    }

    /// Flushes the last cluster and patches sizes, duration and cues. Returns the file path.
    pub fn finish(mut self) -> std::io::Result<PathBuf> {
        if self.layout.is_none() {
            drop(self.out);
            let _ = std::fs::remove_file(&self.path); // nothing was recorded
            return Err(std::io::Error::other("no video was received"));
        }
        let end_ts = self.last_ts;
        self.flush_cluster(end_ts)?;
        let layout = self.layout.take().expect("checked above");
        let cues_pos = self.out.stream_position()?;
        let points: Vec<u8> = self
            .cues
            .iter()
            .flat_map(|&(t, pos)| {
                let track_pos = [uint(&[0xF7], VIDEO_TRACK as u64), uint(&[0xF1], pos)].concat();
                el(&[0xBB], &[uint(&[0xB3], t), el(&[0xB7], &track_pos)].concat())
            })
            .collect();
        self.out.write_all(&el(&[0x1C, 0x53, 0xBB, 0x6B], &points))?;
        let end = self.out.stream_position()?;

        let mut patch = |at: u64, bytes: &[u8]| -> std::io::Result<()> {
            self.out.seek(SeekFrom::Start(at))?;
            self.out.write_all(bytes)
        };
        let mut size = (end - layout.segment_data).to_be_bytes();
        size[0] = 0x01; // 8-byte vint marker (sizes < 2^56)
        patch(layout.segment_size_at, &size)?;
        patch(layout.cues_pos_at, &(cues_pos - layout.segment_data).to_be_bytes())?;
        patch(layout.duration_at, &(end_ts as f64).to_be_bytes())?;
        self.out.flush()?;
        Ok(self.path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vint_sizes() {
        assert_eq!(vint_size(1), vec![0x81]);
        assert_eq!(vint_size(126), vec![0xFE]);
        assert_eq!(vint_size(127), vec![0x40, 0x7F]);
        assert_eq!(vint_size(300), vec![0x41, 0x2C]);
    }

    #[test]
    fn annexb_to_avcc() {
        let buf = [0, 0, 0, 1, 0x67, 0x64, 0x00, 0x2a, 0xac, 0, 0, 1, 0x68, 0xce, 0, 0, 0, 1, 0x65, 0x88];
        let c = avcc(&buf).unwrap();
        assert_eq!(&c[..6], &[1, 0x64, 0x00, 0x2a, 0xff, 0xe1]);
        assert_eq!(length_prefixed(&buf), [&[0, 0, 0, 5, 0x67, 0x64, 0x00, 0x2a, 0xac][..], &[0, 0, 0, 2, 0x68, 0xce], &[0, 0, 0, 2, 0x65, 0x88]].concat());
    }

    #[test]
    fn empty_recording_is_removed() {
        let path = std::env::temp_dir().join(format!("msp-empty-{}.mkv", std::process::id()));
        let r = Recorder::create(&path, 2, 2, 0).unwrap();
        assert!(r.finish().is_err());
        assert!(!path.exists());
    }

    /// Manual check against a captured stream (ffprobe the output):
    /// `REC_IN=dump.h264 REC_OUT=out.mkv cargo test record_file -- --ignored`
    #[test]
    #[ignore]
    fn record_file() {
        let input = std::fs::read(std::env::var("REC_IN").unwrap()).unwrap();
        let mut r = Recorder::create(Path::new(&std::env::var("REC_OUT").unwrap()), 1920, 886, 0).unwrap();
        // iOS sends SPS+PPS+IDR or one slice per frame: split before each SPS / non-IDR slice
        let mut au_starts: Vec<usize> = input
            .windows(5)
            .enumerate()
            .filter(|(_, w)| w[..4] == [0, 0, 0, 1] && matches!(w[4] & 0x1f, 1 | 7))
            .map(|(i, _)| i)
            .collect();
        au_starts.push(input.len());
        for (n, w) in au_starts.windows(2).take(600).enumerate() {
            let au = &input[w[0]..w[1]];
            r.video(au, crate::h264::is_keyframe(au), false).unwrap();
            r.audio(&vec![0.0f32; 1600], 48_000).unwrap();
            if n % 60 == 0 {
                std::thread::sleep(std::time::Duration::from_millis(1000));
            }
        }
        r.finish().unwrap();
    }
}
