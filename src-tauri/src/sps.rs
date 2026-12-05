//! H.264 SPS rewrite for low-latency decoding.
//!
//! iOS (and many Android encoders) send High-profile SPS without VUI
//! `bitstream_restriction`, so a spec-following decoder must assume
//! frames may be reordered and holds up to a full DPB of output (Chromium's
//! GPU path measured ~40 ms vs ~5 ms in software). These streams have no
//! B-frames, so we declare `max_num_reorder_frames = 0`, letting every
//! decoder output each frame immediately.

struct BitReader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> BitReader<'a> {
    fn bit(&mut self) -> Option<u32> {
        let byte = *self.data.get(self.pos / 8)?;
        let b = (byte >> (7 - self.pos % 8)) & 1;
        self.pos += 1;
        Some(b as u32)
    }
    fn bits(&mut self, n: u32) -> Option<u32> {
        (0..n).try_fold(0u32, |acc, _| Some((acc << 1) | self.bit()?))
    }
    fn ue(&mut self) -> Option<u32> {
        let mut zeros = 0;
        while self.bit()? == 0 {
            zeros += 1;
            if zeros > 31 {
                return None;
            }
        }
        Some((1u32 << zeros) - 1 + self.bits(zeros)?)
    }
    fn se(&mut self) -> Option<i32> {
        let k = self.ue()?;
        Some(if k % 2 == 1 { k.div_ceil(2) as i32 } else { -((k / 2) as i32) })
    }
}

#[derive(Default)]
struct BitWriter {
    out: Vec<u8>,
    cur: u8,
    n: u8,
}

impl BitWriter {
    fn bit(&mut self, b: u32) {
        self.cur = (self.cur << 1) | (b as u8 & 1);
        self.n += 1;
        if self.n == 8 {
            self.out.push(self.cur);
            self.cur = 0;
            self.n = 0;
        }
    }
    fn bits(&mut self, v: u32, n: u32) {
        for i in (0..n).rev() {
            self.bit((v >> i) & 1);
        }
    }
    fn ue(&mut self, v: u32) {
        let v1 = v + 1;
        let len = 32 - v1.leading_zeros();
        self.bits(0, len - 1);
        self.bits(v1, len);
    }
    /// rbsp_trailing_bits
    fn finish(mut self) -> Vec<u8> {
        self.bit(1);
        while self.n != 0 {
            self.bit(0);
        }
        self.out
    }
}

fn unescape(nal: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(nal.len());
    let mut zeros = 0;
    for &b in nal {
        if zeros >= 2 && b == 3 {
            zeros = 0;
            continue;
        }
        zeros = if b == 0 { zeros + 1 } else { 0 };
        out.push(b);
    }
    out
}

fn escape(rbsp: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(rbsp.len() + 8);
    let mut zeros = 0;
    for &b in rbsp {
        if zeros >= 2 && b <= 3 {
            out.push(3);
            zeros = 0;
        }
        zeros = if b == 0 { zeros + 1 } else { 0 };
        out.push(b);
    }
    out
}

fn skip_scaling_list(r: &mut BitReader, size: u32) -> Option<()> {
    let (mut last, mut next) = (8i32, 8i32);
    for _ in 0..size {
        if next != 0 {
            next = (last + r.se()? + 256) % 256;
        }
        if next != 0 {
            last = next;
        }
    }
    Some(())
}

fn skip_hrd(r: &mut BitReader) -> Option<()> {
    let cpb_cnt = r.ue()? + 1;
    r.bits(8)?; // bit_rate_scale, cpb_size_scale
    for _ in 0..cpb_cnt {
        r.ue()?;
        r.ue()?;
        r.bit()?;
    }
    r.bits(20)?; // four 5-bit length fields
    Some(())
}

/// Copies `n` bits from reader to writer.
fn copy(r: &mut BitReader, w: &mut BitWriter, n: usize) -> Option<()> {
    for _ in 0..n {
        w.bit(r.bit()?);
    }
    Some(())
}

/// Returns the SPS NAL (header byte included, escaped) with reorder delay 0,
/// or None when it already declares restrictions or cannot be parsed.
pub fn low_latency_sps(nal: &[u8]) -> Option<Vec<u8>> {
    if nal.first()? & 0x1f != 7 {
        return None;
    }
    let rbsp = unescape(&nal[1..]);
    let mut r = BitReader { data: &rbsp, pos: 0 };
    let profile = r.bits(8)?;
    r.bits(16)?; // constraint flags + level
    r.ue()?; // sps id
    if matches!(profile, 100 | 110 | 122 | 244 | 44 | 83 | 86 | 118 | 128 | 138 | 139 | 134 | 135) {
        let chroma = r.ue()?;
        if chroma == 3 {
            r.bit()?;
        }
        r.ue()?;
        r.ue()?;
        r.bit()?;
        if r.bit()? == 1 {
            for i in 0..if chroma == 3 { 12 } else { 8 } {
                if r.bit()? == 1 {
                    skip_scaling_list(&mut r, if i < 6 { 16 } else { 64 })?;
                }
            }
        }
    }
    r.ue()?; // log2_max_frame_num
    match r.ue()? {
        0 => {
            r.ue()?;
        }
        1 => {
            r.bit()?;
            r.se()?;
            r.se()?;
            for _ in 0..r.ue()? {
                r.se()?;
            }
        }
        _ => {}
    }
    let max_refs = r.ue()?;
    r.bit()?;
    r.ue()?;
    r.ue()?;
    if r.bit()? == 0 {
        r.bit()?; // mb_adaptive_frame_field
    }
    r.bit()?; // direct_8x8
    if r.bit()? == 1 {
        for _ in 0..4 {
            r.ue()?;
        }
    }
    let vui_flag_pos = r.pos;
    let vui = r.bit()? == 1;

    let mut w = BitWriter::default();
    let mut src = BitReader { data: &rbsp, pos: 0 };
    copy(&mut src, &mut w, vui_flag_pos)?;
    w.bit(1); // vui_parameters_present_flag
    if vui {
        src.bit()?;
        // walk the existing VUI, copying it, up to bitstream_restriction_flag
        let start = r.pos;
        if r.bit()? == 1 && r.bits(8)? == 255 {
            r.bits(32)?;
        }
        if r.bit()? == 1 {
            r.bit()?;
        }
        if r.bit()? == 1 {
            r.bits(4)?;
            if r.bit()? == 1 {
                r.bits(24)?;
            }
        }
        if r.bit()? == 1 {
            r.ue()?;
            r.ue()?;
        }
        if r.bit()? == 1 {
            r.bits(32)?;
            r.bits(32)?;
            r.bit()?;
        }
        let nal_hrd = r.bit()? == 1;
        if nal_hrd {
            skip_hrd(&mut r)?;
        }
        let vcl_hrd = r.bit()? == 1;
        if vcl_hrd {
            skip_hrd(&mut r)?;
        }
        if nal_hrd || vcl_hrd {
            r.bit()?;
        }
        r.bit()?; // pic_struct_present
        if r.bit()? == 1 {
            return None; // already restricted: leave the encoder's values alone
        }
        copy(&mut src, &mut w, r.pos - 1 - start)?;
    } else {
        w.bits(0, 8); // aspect, overscan, signal_type, chroma_loc, timing, nal hrd, vcl hrd, pic_struct
    }
    w.bit(1); // bitstream_restriction_flag
    w.bit(1); // motion_vectors_over_pic_boundaries
    w.ue(2); // max_bytes_per_pic_denom (spec default)
    w.ue(1); // max_bits_per_mb_denom (spec default)
    w.ue(16); // log2_max_mv_length_horizontal
    w.ue(16); // log2_max_mv_length_vertical
    w.ue(0); // max_num_reorder_frames
    w.ue(max_refs.max(1)); // max_dec_frame_buffering
    let mut out = vec![nal[0]];
    out.extend(escape(&w.finish()));
    Some(out)
}

/// Rewrites every SPS inside an Annex-B buffer; other NALs are copied verbatim.
pub fn patch_annexb(buf: &[u8]) -> Option<Vec<u8>> {
    let starts: Vec<usize> = (0..buf.len().saturating_sub(2))
        .filter(|&i| buf[i] == 0 && buf[i + 1] == 0 && buf[i + 2] == 1)
        .map(|i| i + 3)
        .collect();
    let mut out = Vec::with_capacity(buf.len() + 16);
    let mut changed = false;
    for (k, &s) in starts.iter().enumerate() {
        let mut end = starts.get(k + 1).map_or(buf.len(), |&n| n - 3);
        if starts.get(k + 1).is_some() && end > s && buf[end - 1] == 0 {
            end -= 1; // 4-byte start code of the next NAL
        }
        out.extend_from_slice(&[0, 0, 0, 1]);
        match low_latency_sps(&buf[s..end]) {
            Some(sps) => {
                out.extend_from_slice(&sps);
                changed = true;
            }
            None => out.extend_from_slice(&buf[s..end]),
        }
    }
    changed.then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reads (bitstream_restriction_flag, max_num_reorder_frames) from a patched
    /// test SPS built by `test_sps` (profile 66, no VUI options besides restriction).
    fn read_restriction(nal: &[u8]) -> (bool, u32) {
        let rbsp = unescape(&nal[1..]);
        let mut r = BitReader { data: &rbsp, pos: 0 };
        r.bits(24).unwrap();
        for _ in 0..4 {
            r.ue().unwrap(); // sps id, frame_num, poc type, (refs below)
        }
        r.bit().unwrap(); // gaps
        r.ue().unwrap();
        r.ue().unwrap();
        r.bits(2).unwrap(); // frame_mbs_only, direct_8x8
        r.bit().unwrap(); // cropping
        assert_eq!(r.bit().unwrap(), 1, "vui present");
        assert_eq!(r.bits(8).unwrap(), 0, "no other VUI parts");
        let restricted = r.bit().unwrap() == 1;
        r.bit().unwrap();
        for _ in 0..4 {
            r.ue().unwrap();
        }
        (restricted, r.ue().unwrap())
    }

    fn test_sps() -> Vec<u8> {
        // profile 66, level 31, sps 0, frame_num 4, poc 2, refs 1, 1280x720, no VUI
        let mut w = BitWriter::default();
        w.bits(66, 8);
        w.bits(0, 8);
        w.bits(31, 8);
        for v in [0, 0, 2, 1] {
            w.ue(v);
        }
        w.bit(0);
        w.ue(79);
        w.ue(44);
        for b in [1, 1, 0, 0] {
            w.bit(b);
        }
        let mut nal = vec![0x67];
        nal.extend(escape(&w.finish()));
        nal
    }

    #[test]
    fn exp_golomb_round_trips() {
        let mut w = BitWriter::default();
        for v in [0, 1, 2, 7, 16, 255, 1000] {
            w.ue(v);
        }
        let bytes = w.finish();
        let mut r = BitReader { data: &bytes, pos: 0 };
        for v in [0, 1, 2, 7, 16, 255, 1000] {
            assert_eq!(r.ue(), Some(v));
        }
    }

    #[test]
    fn emulation_prevention_round_trips() {
        let raw = [0, 0, 0, 0, 0, 1, 0, 0, 3, 5];
        assert_eq!(unescape(&escape(&raw)), raw);
        assert_eq!(escape(&[0, 0, 1]), vec![0, 0, 3, 1]);
    }

    #[test]
    fn adds_restriction_to_sps_without_vui() {
        let patched = low_latency_sps(&test_sps()).expect("patched");
        assert_eq!(read_restriction(&patched), (true, 0));
        // patching again is a no-op
        assert!(low_latency_sps(&patched).is_none());
    }

    #[test]
    fn patch_annexb_keeps_other_nals() {
        let mut buf = vec![0, 0, 0, 1];
        buf.extend(test_sps());
        buf.extend([0, 0, 0, 1, 0x68, 0xce, 0x38, 0x80, 0, 0, 1, 0x65, 0x88, 0x84]);
        let out = patch_annexb(&buf).expect("changed");
        assert!(out.ends_with(&[0, 0, 0, 1, 0x68, 0xce, 0x38, 0x80, 0, 0, 0, 1, 0x65, 0x88, 0x84]));
    }
}

/// Manual check against a captured stream:
/// `SPS_IN=dump.h264 SPS_OUT=patched.h264 cargo test patch_file -- --ignored`
#[cfg(test)]
#[test]
#[ignore]
fn patch_file() {
    let input = std::fs::read(std::env::var("SPS_IN").unwrap()).unwrap();
    let out = patch_annexb(&input).expect("stream contains an SPS to patch");
    std::fs::write(std::env::var("SPS_OUT").unwrap(), out).unwrap();
}
