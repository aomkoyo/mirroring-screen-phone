mod adb;
mod airplay;
mod audio;
mod h264;
mod hub;
mod scrcpy;
mod recorder;
mod settings;
mod sps;
mod syscheck;
mod stream;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use tauri::ipc::{Channel, Response};
use tauri::{AppHandle, Emitter, Manager, State, WebviewUrl, WebviewWindowBuilder};

use airplay::{Receiver, SlotStatus};
use hub::{DeviceInfo, Hub};
use settings::Settings;

struct AppState {
    hub: Arc<Hub>,
    settings: Mutex<Settings>,
    receivers: Mutex<Vec<Option<Receiver>>>,
    statuses: Mutex<Vec<SlotStatus>>,
    settings_path: PathBuf,
    data_dir: PathBuf,
    adb: adb::Adb,
    scrcpy_server: PathBuf,
    /// running Android sessions keyed by adb serial
    android: Mutex<HashMap<String, scrcpy::Session>>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// (Re)start every AirPlay slot from current settings.
fn restart_airplay(app: &AppHandle, state: &AppState) {
    let settings = lock(&state.settings).clone();
    let mut receivers = lock(&state.receivers);
    receivers.clear(); // Drop stops the old servers before new ones bind the same ports

    let mut statuses = Vec::new();
    for (i, slot) in settings.airplay_slots.iter().enumerate() {
        if !slot.enabled {
            receivers.push(None);
            statuses.push(SlotStatus::Stopped);
            continue;
        }
        let keyfile = state.data_dir.join(format!("airplay-{i}.pem"));
        let on_start = on_video_start(app, settings.auto_open_viewer);
        match airplay::start(i, slot, &settings, &keyfile, state.hub.clone(), on_start) {
            Ok(r) => {
                statuses.push(SlotStatus::Running { port: r.port });
                receivers.push(Some(r));
            }
            Err(message) => {
                log::error!("slot {i}: {message}");
                statuses.push(SlotStatus::Error { message });
                receivers.push(None);
            }
        }
    }
    *lock(&state.statuses) = statuses;
}

fn on_video_start(app: &AppHandle, auto_open: bool) -> airplay::OnVideoStart {
    let app = app.clone();
    Arc::new(move |id: &str| {
        if auto_open {
            let (app, id) = (app.clone(), id.to_string());
            std::thread::spawn(move || open_viewer_window(&app, &id));
        }
    })
}

fn viewer_label(device_id: &str) -> String {
    let safe: String = device_id.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    format!("viewer-{safe}")
}

fn open_viewer_window(app: &AppHandle, device_id: &str) {
    let label = viewer_label(device_id);
    if let Some(w) = app.get_webview_window(&label) {
        let _ = w.show();
        let _ = w.set_focus();
        return;
    }
    let url = format!("viewer?id={}", urlencoding(device_id));
    let built = WebviewWindowBuilder::new(app, &label, WebviewUrl::App(url.into()))
        .title(format!("Mirror - {device_id}"))
        .inner_size(480.0, 860.0)
        .min_inner_size(200.0, 200.0)
        .build();
    if let Err(e) = built {
        log::error!("open viewer {device_id}: {e}");
    }
}

fn urlencoding(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

#[tauri::command]
fn get_settings(state: State<'_, AppState>) -> Settings {
    lock(&state.settings).clone()
}

#[tauri::command]
fn save_settings(app: AppHandle, state: State<'_, AppState>, settings: Settings) -> Result<Vec<SlotStatus>, String> {
    let settings = settings.sanitized();
    settings.save(&state.settings_path).map_err(|e| e.to_string())?;
    *lock(&state.settings) = settings.clone();
    // open viewers pick up the decoder preference without a restart
    let _ = app.emit("settings-changed", &settings);
    restart_airplay(&app, &state);
    Ok(lock(&state.statuses).clone())
}

#[tauri::command]
fn new_mac() -> String {
    settings::random_mac()
}

#[tauri::command]
fn get_slot_status(state: State<'_, AppState>) -> Vec<SlotStatus> {
    lock(&state.statuses).clone()
}

#[tauri::command]
fn get_devices(state: State<'_, AppState>) -> Vec<DeviceInfo> {
    state.hub.devices()
}

#[tauri::command]
fn subscribe_video(state: State<'_, AppState>, device_id: String, on_packet: Channel<Response>) -> serde_json::Value {
    let (id, complete) = state.hub.stream(&device_id).subscribe(on_packet);
    serde_json::json!({ "id": id, "complete": complete })
}

#[tauri::command]
fn unsubscribe_video(state: State<'_, AppState>, device_id: String, id: u32) {
    state.hub.stream(&device_id).unsubscribe(id);
}

/// Viewer-side latency summary, logged so it can be read next to the backend numbers.
/// Viewer volume for one device, 0.0..=1.0 (multiplied with the sender's own volume).
#[tauri::command]
fn set_volume(state: State<'_, AppState>, device_id: String, volume: f32) {
    let v = if volume.is_finite() { volume.clamp(0.0, 1.0) } else { 1.0 };
    state.hub.volume(&device_id).store(v.to_bits(), std::sync::atomic::Ordering::Relaxed);
}

#[tauri::command]
fn report_latency(device_id: String, summary: String) {
    log::info!("viewer {device_id}: {summary}");
}

#[tauri::command]
async fn android_devices(state: State<'_, AppState>) -> Result<Vec<adb::AndroidDevice>, String> {
    state.adb.devices()
}

#[tauri::command]
fn android_sessions(state: State<'_, AppState>) -> Vec<String> {
    lock(&state.android).keys().cloned().collect()
}

#[tauri::command]
fn android_start(app: AppHandle, state: State<'_, AppState>, serial: String, model: String) {
    let s = lock(&state.settings).clone();
    let opts = scrcpy::Options {
        max_size: s.width.max(s.height),
        max_fps: s.fps,
        bit_rate: s.android_bitrate_mbps * 1_000_000,
    };
    let session = scrcpy::start(
        state.adb.clone(),
        state.scrcpy_server.clone(),
        serial.clone(),
        model,
        opts,
        state.hub.clone(),
        on_video_start(&app, s.auto_open_viewer),
    );
    // replacing an old session drops (stops) it
    lock(&state.android).insert(serial, session);
}

#[tauri::command]
fn android_stop(state: State<'_, AppState>, serial: String) {
    lock(&state.android).remove(&serial);
}

/// `adb connect host:port` for wireless debugging.
#[tauri::command]
async fn adb_connect(state: State<'_, AppState>, address: String) -> Result<String, String> {
    let ok = address.chars().all(|c| c.is_ascii_alphanumeric() || ".:-[]".contains(c));
    if address.is_empty() || !ok {
        return Err("Enter an address like 192.168.1.20:5555".into());
    }
    let out = state.adb.run_ok(&["connect", &address])?;
    if out.contains("connected") && !out.contains("cannot") && !out.contains("failed") {
        Ok(out)
    } else {
        Err(out)
    }
}

#[tauri::command]
async fn system_check(state: State<'_, AppState>) -> Result<Vec<syscheck::Check>, String> {
    let adb_ok = state.adb.run(&["version"]).is_ok_and(|o| o.status.success());
    let scrcpy_ok = state.scrcpy_server.exists();
    tauri::async_runtime::spawn_blocking(move || syscheck::run(adb_ok, scrcpy_ok)).await.map_err(|e| e.to_string())?
}

/// Shows a UAC prompt when the fix needs admin; resolves once it is applied.
#[tauri::command]
async fn system_fix(id: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || syscheck::fix(&id)).await.map_err(|e| e.to_string())?
}

/// Recordings go to <Videos>/Mirroring Screen Phone/<file_name>.mkv.
#[tauri::command]
fn start_recording(
    app: AppHandle,
    state: State<'_, AppState>,
    device_id: String,
    file_name: String,
    width: u32,
    height: u32,
) -> Result<String, String> {
    let bad = |c: char| c.is_control() || r#"<>:"/\|?*"#.contains(c);
    if file_name.trim().is_empty() || file_name.len() > 120 || file_name.contains("..") || file_name.chars().any(bad) {
        return Err("invalid file name".into());
    }
    let dir = app.path().video_dir().map_err(|e| e.to_string())?.join("Mirroring Screen Phone");
    let path = dir.join(format!("{}.mkv", file_name.trim()));
    state.hub.stream(&device_id).start_recording(&path, width, height)?;
    log::info!("{device_id}: recording to {}", path.display());
    Ok(path.display().to_string())
}

#[tauri::command]
fn stop_recording(state: State<'_, AppState>, device_id: String) -> Result<Option<String>, String> {
    match state.hub.stream(&device_id).stop_recording() {
        None => Ok(None),
        Some(r) => r.map(|p| Some(p.display().to_string())),
    }
}

#[tauri::command]
fn recording_path(state: State<'_, AppState>, device_id: String) -> Option<String> {
    state.hub.stream(&device_id).recording_path().map(|p| p.display().to_string())
}

#[tauri::command]
async fn open_viewer(app: AppHandle, device_id: String) {
    open_viewer_window(&app, &device_id);
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(
            tauri_plugin_log::Builder::new()
                .level(log::LevelFilter::Info)
                .max_file_size(5_000_000)
                .build(),
        )
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            let config_dir = app.path().app_config_dir()?;
            let data_dir = app.path().app_data_dir()?;
            std::fs::create_dir_all(&data_dir)?;
            let settings_path = config_dir.join("settings.json");
            let resource_dir = app.path().resource_dir().ok();
            let settings = Settings::load(&settings_path);
            // persist generated MACs right away so slot identity is stable
            if let Err(e) = settings.save(&settings_path) {
                log::warn!("could not save settings: {e}");
            }
            let state = AppState {
                hub: Arc::new(Hub::new(app.handle().clone())),
                settings: Mutex::new(settings),
                receivers: Mutex::default(),
                statuses: Mutex::default(),
                settings_path,
                data_dir,
                adb: adb::Adb::locate(resource_dir.as_deref()),
                scrcpy_server: resource_dir.unwrap_or_default().join("scrcpy-server"),
                android: Mutex::default(),
            };
            app.manage(state);
            let handle = app.handle().clone();
            std::thread::spawn(move || restart_airplay(&handle, &handle.state::<AppState>()));
            Ok(())
        })
        .on_window_event(|window, event| {
            // closing a viewer only hides it: AirPlay sends a single keyframe per session,
            // so a viewer that stops decoding cannot cleanly rejoin a long stream
            if window.label().starts_with("viewer-") {
                if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                    api.prevent_close();
                    let _ = window.hide();
                }
                return;
            }
            // closing the main window quits the app (viewers are secondary)
            if window.label() == "main" {
                if let tauri::WindowEvent::Destroyed = event {
                    let app = window.app_handle();
                    let state = app.state::<AppState>();
                    lock(&state.receivers).clear();
                    lock(&state.android).clear();
                    app.exit(0);
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            get_settings,
            save_settings,
            new_mac,
            get_slot_status,
            get_devices,
            subscribe_video,
            unsubscribe_video,
            report_latency,
            set_volume,
            android_devices,
            android_sessions,
            android_start,
            android_stop,
            adb_connect,
            open_viewer,
            start_recording,
            stop_recording,
            recording_path,
            system_check,
            system_fix
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn viewer_labels_are_window_safe() {
        assert_eq!(viewer_label("airplay-0"), "viewer-airplay-0");
        assert_eq!(viewer_label("scrcpy:R58M 1"), "viewer-scrcpy-R58M-1");
    }

    #[test]
    fn urlencoding_escapes_reserved() {
        assert_eq!(urlencoding("a b&c"), "a%20b%26c");
    }
}
