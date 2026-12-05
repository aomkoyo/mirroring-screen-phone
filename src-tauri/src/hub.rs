//! Registry of connected devices and their media streams, shared by all sources.
use std::collections::HashMap;
use std::sync::atomic::AtomicU32;
use std::sync::{Arc, Mutex};

use serde::Serialize;
use tauri::{AppHandle, Emitter};

use crate::stream::Stream;

#[derive(Serialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    Airplay,
    Scrcpy,
    Miracast,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct DeviceInfo {
    pub id: String,
    pub source: Source,
    /// receiver / slot label the device connected to
    pub receiver: String,
    pub name: String,
    pub model: String,
    pub width: u32,
    pub height: u32,
}

pub struct Hub {
    app: AppHandle,
    devices: Mutex<HashMap<String, DeviceInfo>>,
    streams: Mutex<HashMap<String, Arc<Stream>>>,
    /// per-device user volume (f32 bits, 0..=1), survives reconnects
    volumes: Mutex<HashMap<String, Arc<AtomicU32>>>,
}

impl Hub {
    pub fn new(app: AppHandle) -> Self {
        Self { app, devices: Mutex::default(), streams: Mutex::default(), volumes: Mutex::default() }
    }

    pub fn volume(&self, id: &str) -> Arc<AtomicU32> {
        let mut v = self.volumes.lock().unwrap_or_else(|e| e.into_inner());
        v.entry(id.to_string()).or_insert_with(|| Arc::new(AtomicU32::new(1.0f32.to_bits()))).clone()
    }

    pub fn stream(&self, id: &str) -> Arc<Stream> {
        let mut s = self.streams.lock().unwrap_or_else(|e| e.into_inner());
        s.entry(id.to_string()).or_default().clone()
    }

    pub fn devices(&self) -> Vec<DeviceInfo> {
        let d = self.devices.lock().unwrap_or_else(|e| e.into_inner());
        let mut v: Vec<_> = d.values().cloned().collect();
        v.sort_by(|a, b| a.id.cmp(&b.id));
        v
    }

    /// Insert-or-update; returns true when the device is new (caller may open a viewer).
    pub fn upsert(&self, info: DeviceInfo) -> bool {
        let is_new = {
            let mut d = self.devices.lock().unwrap_or_else(|e| e.into_inner());
            d.insert(info.id.clone(), info).is_none()
        };
        self.notify();
        is_new
    }

    pub fn update(&self, id: &str, f: impl FnOnce(&mut DeviceInfo)) {
        {
            let mut d = self.devices.lock().unwrap_or_else(|e| e.into_inner());
            match d.get_mut(id) {
                Some(dev) => f(dev),
                None => return,
            }
        }
        self.notify();
    }

    pub fn remove(&self, id: &str) {
        let removed = self.devices.lock().unwrap_or_else(|e| e.into_inner()).remove(id);
        let stream = self.stream(id);
        stream.reset();
        if let Some(done) = stream.stop_recording() {
            match &done {
                Ok(path) => log::info!("{id}: recording saved to {}", path.display()),
                Err(e) => log::warn!("{id}: recording failed: {e}"),
            }
            let _ = self.app.emit("recording-stopped", serde_json::json!({ "id": id }));
        }
        if removed.is_some() {
            self.notify();
            let _ = self.app.emit("device-disconnected", id);
        }
    }

    /// Surface a per-device failure (e.g. scrcpy could not start) to the UI.
    pub fn error(&self, id: &str, message: &str) {
        let _ = self.app.emit("device-error", serde_json::json!({ "id": id, "message": message }));
    }

    fn notify(&self) {
        let _ = self.app.emit("devices-changed", self.devices());
    }
}
