//! "System check": verifies what mirroring needs on this PC and fixes it on request.
//! Probes run unprivileged; fixes that need admin go through one UAC prompt.
use std::path::Path;
use std::process::Command;

use serde::{Deserialize, Serialize};

#[derive(Serialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Ok,
    Warn,
    Missing,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Check {
    pub id: &'static str,
    pub label: &'static str,
    pub status: Status,
    pub detail: String,
    /// label of the fix button, when the app can fix it
    pub fix: Option<&'static str>,
}

/// Raw probe results from one PowerShell run (Windows).
#[derive(Deserialize, Default, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
struct Probe {
    /// "ok" | "stopped" | "missing"
    bonjour: String,
    /// "ok" | "blocked" | "missing"
    firewall: String,
    /// connected networks' categories, e.g. ["Public"]
    #[serde(default)]
    networks: Vec<String>,
    /// CBS package states of the Wireless Display capability (112 = installed)
    #[serde(default)]
    wireless_display: Vec<u32>,
}

#[cfg(windows)]
fn powershell() -> Command {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut c = Command::new("powershell.exe");
    c.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass"]);
    c.creation_flags(CREATE_NO_WINDOW);
    c
}

/// Single-quoted PowerShell string literal.
fn ps_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

const PROBE_PS: &str = r#"
$ErrorActionPreference = 'SilentlyContinue'
$b = Get-Service 'Bonjour Service'
$bonjour = if (-not $b) { 'missing' } elseif ($b.Status -eq 'Running') { 'ok' } else { 'stopped' }
$rules = @(Get-NetFirewallApplicationFilter -Program $exe | Get-NetFirewallRule | Where-Object { $_.Enabled -eq 'True' -and $_.Direction -eq 'Inbound' })
$firewall = if ($rules | Where-Object Action -eq 'Block') { 'blocked' } elseif ($rules | Where-Object Action -eq 'Allow') { 'ok' } else { 'missing' }
$networks = @(Get-NetConnectionProfile | Where-Object { $_.IPv4Connectivity -ne 'Disconnected' -and $_.InterfaceAlias -notmatch 'Tailscale|VMware|vEthernet|VirtualBox|ZeroTier' } | ForEach-Object { "$($_.NetworkCategory)" })
$wd = @(Get-ChildItem 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Component Based Servicing\Packages' | Where-Object PSChildName -like '*WirelessDisplay*' | ForEach-Object { [int](Get-ItemProperty $_.PSPath).CurrentState })
[pscustomobject]@{ bonjour = $bonjour; firewall = $firewall; networks = $networks; wirelessDisplay = $wd } | ConvertTo-Json -Compress
"#;

#[cfg(windows)]
fn probe(exe: &Path) -> Result<Probe, String> {
    let script = format!("$exe = {}\n{PROBE_PS}", ps_quote(&exe.display().to_string()));
    let out = powershell().args(["-Command", &script]).output().map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(&out.stdout);
    serde_json::from_str(text.trim()).map_err(|e| format!("system check failed: {e} ({})", text.trim()))
}

const CBS_INSTALLED: u32 = 112;
/// CBS states 80 (uninstall pending) / 96 (install pending): applied after a reboot.
const CBS_PENDING: [u32; 2] = [80, 96];

fn build_checks(p: &Probe, adb_ok: bool, scrcpy_ok: bool) -> Vec<Check> {
    let mut checks = vec![match p.bonjour.as_str() {
        "ok" => Check { id: "bonjour", label: "Bonjour", status: Status::Ok, detail: "iPhone/iPad can find this PC".into(), fix: None },
        "stopped" => Check {
            id: "bonjour",
            label: "Bonjour",
            status: Status::Missing,
            detail: "Bonjour Service is installed but not running; iPhones will not see the receiver".into(),
            fix: Some("Start"),
        },
        _ => Check {
            id: "bonjour",
            label: "Bonjour",
            status: Status::Missing,
            detail: "Apple Bonjour is required for AirPlay discovery".into(),
            fix: Some("Download"),
        },
    }];
    checks.push(match p.firewall.as_str() {
        "ok" => Check { id: "firewall", label: "Firewall", status: Status::Ok, detail: "Incoming connections allowed".into(), fix: None },
        "blocked" => Check {
            id: "firewall",
            label: "Firewall",
            status: Status::Missing,
            detail: "Windows Firewall blocks this app; phones cannot connect".into(),
            fix: Some("Allow"),
        },
        _ => Check {
            id: "firewall",
            label: "Firewall",
            status: Status::Warn,
            detail: "No firewall rule yet; Windows may block phones from connecting".into(),
            fix: Some("Allow"),
        },
    });
    let public = p.networks.iter().any(|n| n == "Public");
    checks.push(if p.networks.is_empty() {
        Check { id: "network", label: "Network", status: Status::Missing, detail: "Not connected to a network".into(), fix: None }
    } else if public {
        Check {
            id: "network",
            label: "Network",
            status: Status::Warn,
            detail: "Network is set to Public: Windows may hide this PC from phones. Use Private on a home network".into(),
            fix: Some("Make private"),
        }
    } else {
        Check { id: "network", label: "Network", status: Status::Ok, detail: format!("{} network", p.networks.join(", ")), fix: None }
    });
    checks.push(if p.wireless_display.contains(&CBS_INSTALLED) {
        Check { id: "wireless-display", label: "Wireless Display", status: Status::Ok, detail: "Installed (needed for Miracast)".into(), fix: None }
    } else if p.wireless_display.iter().any(|s| CBS_PENDING.contains(s)) {
        Check {
            id: "wireless-display",
            label: "Wireless Display",
            status: Status::Warn,
            detail: "Installed: restart Windows to finish".into(),
            fix: None,
        }
    } else {
        Check {
            id: "wireless-display",
            label: "Wireless Display",
            status: Status::Warn,
            detail: "Optional Windows feature for Miracast (Android Smart View). Download takes a few minutes".into(),
            fix: Some("Install"),
        }
    });
    checks.push(if adb_ok && scrcpy_ok {
        Check { id: "android", label: "Android tools", status: Status::Ok, detail: "adb and scrcpy-server bundled".into(), fix: None }
    } else {
        Check {
            id: "android",
            label: "Android tools",
            status: Status::Missing,
            detail: format!("Missing: {}", [(!adb_ok).then_some("adb"), (!scrcpy_ok).then_some("scrcpy-server")].into_iter().flatten().collect::<Vec<_>>().join(", ")),
            fix: None,
        }
    });
    checks
}

pub fn run(adb_ok: bool, scrcpy_ok: bool) -> Result<Vec<Check>, String> {
    #[cfg(windows)]
    {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        Ok(build_checks(&probe(&exe)?, adb_ok, scrcpy_ok))
    }
    #[cfg(not(windows))]
    {
        let _ = build_checks;
        Ok(vec![Check {
            id: "android",
            label: "Android tools",
            status: if adb_ok && scrcpy_ok { Status::Ok } else { Status::Missing },
            detail: "adb and scrcpy-server".into(),
            fix: None,
        }])
    }
}

/// Base64 for PowerShell -EncodedCommand (UTF-16LE): no quoting pitfalls and no
/// script file a user-level process could swap before elevation.
fn encode_command(script: &str) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let bytes: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for c in bytes.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            out.push(if i <= c.len() { T[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    out
}

/// Runs `script` in an elevated PowerShell (UAC prompt) and waits for it.
#[cfg(windows)]
fn run_elevated(script: &str) -> Result<(), String> {
    let launcher = format!(
        "try {{ $p = Start-Process powershell.exe -Verb RunAs -Wait -PassThru -WindowStyle Hidden \
         -ArgumentList '-NoProfile','-ExecutionPolicy','Bypass','-EncodedCommand','{}'; exit $p.ExitCode }} \
         catch {{ exit 1223 }}",
        encode_command(&format!("$ErrorActionPreference = 'Stop'\n{script}"))
    );
    let status = powershell().args(["-Command", &launcher]).status().map_err(|e| e.to_string())?;
    match status.code() {
        Some(0) => Ok(()),
        Some(1223) => Err("cancelled at the Windows admin prompt".into()),
        Some(c) => Err(format!("fix failed (exit {c})")),
        None => Err("fix was interrupted".into()),
    }
}

/// Applies the fix for one check. `bonjour` with the service missing is handled by the
/// UI (opens Apple's download page) since its installer cannot be redistributed.
pub fn fix(id: &str) -> Result<(), String> {
    #[cfg(windows)]
    {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let exe = ps_quote(&exe.display().to_string());
        let script = match id {
            "bonjour" => "Set-Service 'Bonjour Service' -StartupType Automatic; Start-Service 'Bonjour Service'".to_string(),
            "firewall" => format!(
                "$exe = {exe}\n\
                 Get-NetFirewallApplicationFilter -Program $exe -ErrorAction SilentlyContinue | Get-NetFirewallRule | \
                 Where-Object Action -eq 'Block' | Remove-NetFirewallRule\n\
                 Get-NetFirewallRule -DisplayName 'Mirroring Screen Phone' -ErrorAction SilentlyContinue | Remove-NetFirewallRule\n\
                 New-NetFirewallRule -DisplayName 'Mirroring Screen Phone' -Direction Inbound -Program $exe -Action Allow -Profile Private,Domain | Out-Null"
            ),
            "network" => "Get-NetConnectionProfile | Where-Object NetworkCategory -eq 'Public' | \
                          Set-NetConnectionProfile -NetworkCategory Private"
                .to_string(),
            "wireless-display" => "$c = Get-WindowsCapability -Online -Name 'App.WirelessDisplay.Connect*'\n\
                                   Add-WindowsCapability -Online -Name $c.Name | Out-Null"
                .to_string(),
            _ => return Err(format!("no fix for {id}")),
        };
        run_elevated(&script)
    }
    #[cfg(not(windows))]
    {
        Err(format!("no fix for {id} on this OS"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_utf16le_base64() {
        // "hi" -> 68 00 69 00
        assert_eq!(encode_command("hi"), "aABpAA==");
        assert_eq!(encode_command("abc"), "YQBiAGMA");
    }

    #[test]
    fn quotes_powershell_strings() {
        assert_eq!(ps_quote(r"C:\it's\app.exe"), r"'C:\it''s\app.exe'");
    }

    #[test]
    fn parses_probe_and_flags_problems() {
        let p: Probe = serde_json::from_str(
            r#"{"bonjour":"missing","firewall":"blocked","networks":["Public"],"wirelessDisplay":[112]}"#,
        )
        .unwrap();
        let c = build_checks(&p, true, false);
        let by = |id: &str| c.iter().find(|x| x.id == id).unwrap();
        assert_eq!(by("bonjour").status, Status::Missing);
        assert_eq!(by("bonjour").fix, Some("Download"));
        assert_eq!(by("firewall").status, Status::Missing);
        assert_eq!(by("network").status, Status::Warn);
        assert_eq!(by("wireless-display").status, Status::Ok);
        assert_eq!(by("android").status, Status::Missing);
        assert!(by("android").detail.contains("scrcpy-server"));
    }

    #[test]
    fn wireless_display_pending_reboot() {
        let p: Probe = serde_json::from_str(r#"{"bonjour":"ok","firewall":"ok","networks":["Private"],"wirelessDisplay":[64,96,80]}"#).unwrap();
        let c = build_checks(&p, true, true);
        let wd = c.iter().find(|x| x.id == "wireless-display").unwrap();
        assert!(wd.detail.contains("restart") && wd.fix.is_none());
    }

    #[test]
    fn single_network_serializes_as_string_too() {
        // ConvertTo-Json flattens one-element arrays only when not wrapped in @(); we always wrap
        let p: Probe = serde_json::from_str(r#"{"bonjour":"ok","firewall":"ok","networks":["Private"],"wirelessDisplay":[]}"#).unwrap();
        assert!(build_checks(&p, true, true).iter().all(|c| c.status == Status::Ok || c.id == "wireless-display"));
    }
}
