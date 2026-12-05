//! Thin wrapper around the bundled `adb` binary.
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde::Serialize;

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AndroidDevice {
    pub serial: String,
    /// "device" | "unauthorized" | "offline" | ...
    pub state: String,
    pub model: String,
}

#[derive(Clone)]
pub struct Adb {
    exe: PathBuf,
}

impl Adb {
    /// Bundled adb (resources/adb) first, then whatever `adb` is on PATH.
    pub fn locate(resource_dir: Option<&Path>) -> Self {
        let name = if cfg!(windows) { "adb.exe" } else { "adb" };
        let bundled = resource_dir.map(|d| d.join("adb").join(name)).filter(|p| p.exists());
        Self { exe: bundled.unwrap_or_else(|| PathBuf::from(name)) }
    }

    pub fn command(&self) -> Command {
        let mut c = Command::new(&self.exe);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            c.creation_flags(CREATE_NO_WINDOW);
        }
        c
    }

    pub fn run(&self, args: &[&str]) -> Result<Output, String> {
        self.command().args(args).output().map_err(|e| format!("adb not available: {e}"))
    }

    /// Run and return stdout, failing on a non-zero exit.
    pub fn run_ok(&self, args: &[&str]) -> Result<String, String> {
        let out = self.run(args)?;
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if out.status.success() {
            Ok(stdout)
        } else {
            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
            Err(if stderr.is_empty() { stdout } else { stderr })
        }
    }

    pub fn devices(&self) -> Result<Vec<AndroidDevice>, String> {
        Ok(parse_devices(&self.run_ok(&["devices", "-l"])?))
    }
}

/// Parses `adb devices -l` output.
pub fn parse_devices(out: &str) -> Vec<AndroidDevice> {
    out.lines()
        .filter(|l| !l.starts_with("List of devices") && !l.starts_with('*') && !l.trim().is_empty())
        .filter_map(|l| {
            let mut parts = l.split_whitespace();
            let serial = parts.next()?.to_string();
            let state = parts.next()?.to_string();
            let model = parts
                .find_map(|p| p.strip_prefix("model:"))
                .map(|m| m.replace('_', " "))
                .unwrap_or_else(|| serial.clone());
            Some(AndroidDevice { serial, state, model })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_usb_wifi_and_unauthorized() {
        let out = "List of devices attached\n\
            R58M123ABC             device usb:1-1 product:beyond1 model:SM_G973F device:beyond1 transport_id:1\n\
            192.168.1.20:5555      device product:x model:Pixel_7 device:panther transport_id:2\n\
            emulator-5554          unauthorized transport_id:3\n";
        let d = parse_devices(out);
        assert_eq!(d.len(), 3);
        assert_eq!(d[0], AndroidDevice { serial: "R58M123ABC".into(), state: "device".into(), model: "SM G973F".into() });
        assert_eq!(d[1].serial, "192.168.1.20:5555");
        assert_eq!(d[1].model, "Pixel 7");
        assert_eq!(d[2].state, "unauthorized");
        assert_eq!(d[2].model, "emulator-5554");
    }

    #[test]
    fn ignores_daemon_banner_and_empty() {
        let out = "* daemon not running; starting now at tcp:5037\n* daemon started successfully\nList of devices attached\n\n";
        assert!(parse_devices(out).is_empty());
    }
}
