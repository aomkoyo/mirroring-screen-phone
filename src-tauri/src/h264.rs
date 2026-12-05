//! Minimal Annex-B helpers: enough to find NAL types for keyframe caching.

pub const NAL_IDR: u8 = 5;
pub const NAL_SPS: u8 = 7;

/// NAL unit types in an Annex-B buffer (3- or 4-byte start codes).
pub fn nal_types(buf: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut i = 0;
    while i + 3 <= buf.len() {
        if buf[i] == 0 && buf[i + 1] == 0 && buf[i + 2] == 1 {
            if let Some(&h) = buf.get(i + 3) {
                out.push(h & 0x1f);
            }
            i += 3;
        } else {
            i += 1;
        }
    }
    out
}

/// A packet a fresh decoder can start from: carries SPS and an IDR slice.
pub fn is_keyframe(buf: &[u8]) -> bool {
    let t = nal_types(buf);
    t.contains(&NAL_SPS) && t.contains(&NAL_IDR)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_types_with_mixed_start_codes() {
        let buf = [0, 0, 0, 1, 0x67, 0xaa, 0, 0, 1, 0x68, 0xbb, 0, 0, 0, 1, 0x65, 0xcc];
        assert_eq!(nal_types(&buf), vec![7, 8, 5]);
        assert!(is_keyframe(&buf));
    }

    #[test]
    fn p_frame_is_not_keyframe() {
        let buf = [0, 0, 0, 1, 0x41, 0x9a, 0x00];
        assert_eq!(nal_types(&buf), vec![1]);
        assert!(!is_keyframe(&buf));
    }

    #[test]
    fn empty_and_truncated_buffers_are_safe() {
        assert!(nal_types(&[]).is_empty());
        assert!(nal_types(&[0, 0, 1]).is_empty());
    }
}
