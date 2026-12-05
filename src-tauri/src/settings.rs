//! Persisted user settings (JSON in the app config dir).
use std::collections::hash_map::RandomState;
use std::hash::BuildHasher;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

pub const MAX_SLOTS: usize = 8;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AirplaySlot {
    pub name: String,
    pub enabled: bool,
    /// stable per slot so iOS keeps recognising (and pairing with) the receiver
    pub mac: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub airplay_slots: Vec<AirplaySlot>,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub auto_open_viewer: bool,
    /// viewer video decoder: "auto" (GPU, CPU fallback), "gpu" or "cpu"
    pub decoder: String,
    /// Android (scrcpy) encoder bitrate
    pub android_bitrate_mbps: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            airplay_slots: vec![AirplaySlot {
                name: default_slot_name(0),
                enabled: true,
                mac: random_mac(),
            }],
            width: 1920,
            height: 1080,
            fps: 60,
            auto_open_viewer: true,
            decoder: "auto".into(),
            android_bitrate_mbps: 8,
        }
    }
}

pub fn default_slot_name(i: usize) -> String {
    let host = std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "Desktop".into());
    if i == 0 { format!("{host} Mirror") } else { format!("{host} Mirror {}", i + 1) }
}

/// Locally administered unicast MAC (bit 1 set, bit 0 clear).
pub fn random_mac() -> String {
    let r = RandomState::new().hash_one(std::time::SystemTime::now()).to_le_bytes();
    let first = (r[0] & 0xfc) | 0x02;
    format!("{first:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}", r[1], r[2], r[3], r[4], r[5])
}

impl Settings {
    /// Clamp values coming from the UI / disk before they reach the C library.
    pub fn sanitized(mut self) -> Self {
        self.airplay_slots.truncate(MAX_SLOTS);
        for (i, s) in self.airplay_slots.iter_mut().enumerate() {
            s.name = s.name.trim().chars().take(60).collect();
            if s.name.is_empty() {
                s.name = default_slot_name(i);
            }
            if !is_valid_mac(&s.mac) {
                s.mac = random_mac();
            }
        }
        self.width = self.width.clamp(320, 3840);
        self.height = self.height.clamp(240, 2160);
        self.fps = self.fps.clamp(15, 60);
        if !["auto", "gpu", "cpu"].contains(&self.decoder.as_str()) {
            self.decoder = "auto".into();
        }
        self.android_bitrate_mbps = self.android_bitrate_mbps.clamp(1, 50);
        self
    }

    pub fn load(path: &PathBuf) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str::<Settings>(&s).ok())
            .unwrap_or_default()
            .sanitized()
    }

    pub fn save(&self, path: &PathBuf) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(path, serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?)
    }
}

fn is_valid_mac(s: &str) -> bool {
    let parts: Vec<_> = s.split(':').collect();
    parts.len() == 6 && parts.iter().all(|p| p.len() == 2 && u8::from_str_radix(p, 16).is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn random_mac_is_valid_and_locally_administered() {
        let m = random_mac();
        assert!(is_valid_mac(&m), "{m}");
        let first = u8::from_str_radix(&m[..2], 16).unwrap();
        assert_eq!(first & 0x03, 0x02);
    }

    #[test]
    fn sanitize_fixes_bad_input() {
        let s = Settings {
            airplay_slots: vec![AirplaySlot { name: "  ".into(), enabled: true, mac: "zz".into() }; 12],
            width: 99999,
            height: 1,
            fps: 500,
            auto_open_viewer: true,
            decoder: "turbo".into(),
            android_bitrate_mbps: 0,
        }
        .sanitized();
        assert_eq!(s.airplay_slots.len(), MAX_SLOTS);
        assert!(!s.airplay_slots[0].name.is_empty());
        assert!(is_valid_mac(&s.airplay_slots[0].mac));
        assert_eq!((s.width, s.height, s.fps), (3840, 240, 60));
        assert_eq!(s.decoder, "auto");
        assert_eq!(s.android_bitrate_mbps, 1);
    }
}
