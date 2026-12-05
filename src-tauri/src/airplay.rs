//! Safe wrapper over uxplay-sys: one AirPlay receiver per configured slot.
use std::ffi::{c_char, c_float, c_int, c_uchar, c_void, CStr, CString};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde::Serialize;
use uxplay_sys as ffi;

use crate::audio::AudioSink;
use crate::hub::{DeviceInfo, Hub, Source};
use crate::settings::{AirplaySlot, Settings};
use crate::stream::Stream;

/// UxPlay log levels (logger.h): 3 = ERR, 4 = WARNING, 6 = INFO, 7 = DEBUG.
const LOG_INFO: c_int = 6;

/// Fixed per-slot ports so firewall prompts and diagnostics stay predictable.
/// Slot 0 uses UxPlay's classic layout (7000/7100/7011/6001/6000).
pub fn slot_ports(i: usize) -> [u16; 5] {
    let o = (i as u16) * 10;
    [7000 + o, 7100 + o, 7011 + o, 6001 + o, 6000 + o]
}

pub type OnVideoStart = Arc<dyn Fn(&str) + Send + Sync>;

struct SlotCtx {
    hub: Arc<Hub>,
    device_id: String,
    receiver: String,
    stream: Arc<Stream>,
    client_name: Mutex<(String, String)>,
    size: Mutex<(u32, u32)>,
    video_started: AtomicBool,
    audio: Mutex<Option<AudioSink>>,
    on_video_start: OnVideoStart,
}

impl SlotCtx {
    fn device_info(&self) -> DeviceInfo {
        let (w, h) = *self.size.lock().unwrap_or_else(|e| e.into_inner());
        let (name, model) = self.client_name.lock().unwrap_or_else(|e| e.into_inner()).clone();
        DeviceInfo {
            id: self.device_id.clone(),
            source: Source::Airplay,
            receiver: self.receiver.clone(),
            name: if name.is_empty() { "Apple device".into() } else { name },
            model,
            width: w,
            height: h,
        }
    }

    fn disconnect(&self) {
        self.video_started.store(false, Ordering::SeqCst);
        *self.audio.lock().unwrap_or_else(|e| e.into_inner()) = None;
        self.hub.remove(&self.device_id);
    }
}

pub struct Receiver {
    server: *mut ffi::mirror_server_t,
    ctx: *mut SlotCtx,
    pub port: u16,
}

// SAFETY: the server handle is only touched in `Drop` (mirror_server_stop is thread-safe
// with respect to its own worker threads) and ctx is only freed after the server stopped.
unsafe impl Send for Receiver {}
unsafe impl Sync for Receiver {}

impl Drop for Receiver {
    fn drop(&mut self) {
        // SAFETY: server came from mirror_server_start; stop joins every callback thread,
        // so no callback can observe ctx after this returns.
        unsafe { ffi::mirror_server_stop(self.server) };
        // SAFETY: ctx was produced by Box::into_raw in start() and is freed exactly once.
        let ctx = unsafe { Box::from_raw(self.ctx) };
        ctx.disconnect();
    }
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase", tag = "state")]
pub enum SlotStatus {
    Stopped,
    Running { port: u16 },
    Error { message: String },
}

pub fn start(
    index: usize,
    slot: &AirplaySlot,
    settings: &Settings,
    keyfile: &Path,
    hub: Arc<Hub>,
    on_video_start: OnVideoStart,
) -> Result<Receiver, String> {
    let device_id = format!("airplay-{index}");
    let ctx = Box::into_raw(Box::new(SlotCtx {
        stream: hub.stream(&device_id),
        hub,
        device_id,
        receiver: slot.name.clone(),
        client_name: Mutex::default(),
        size: Mutex::default(),
        video_started: AtomicBool::new(false),
        audio: Mutex::new(None),
        on_video_start,
    }));

    let name = CString::new(slot.name.clone()).map_err(|_| "invalid name".to_string())?;
    let mac = CString::new(slot.mac.clone()).map_err(|_| "invalid mac".to_string())?;
    let key = CString::new(keyfile.to_string_lossy().into_owned())
        .map_err(|_| "invalid keyfile path".to_string())?;
    let p = slot_ports(index);
    let cfg = ffi::mirror_config_t {
        name: name.as_ptr(),
        mac: mac.as_ptr(),
        keyfile: key.as_ptr(),
        width: settings.width as c_int,
        height: settings.height as c_int,
        fps: settings.fps as c_int,
        log_level: LOG_INFO,
        tcp_rtsp_port: p[0],
        tcp_mirror_port: p[1],
        udp_timing_port: p[2],
        udp_control_port: p[3],
        udp_data_port: p[4],
    };
    let cbs = ffi::mirror_callbacks_t {
        user: ctx.cast(),
        on_video: Some(on_video),
        on_audio: Some(on_audio),
        on_event: Some(on_event),
        on_size: Some(on_size),
        on_client: Some(on_client),
        on_volume: Some(on_volume),
        on_log: Some(on_log),
    };
    let mut err: c_int = 0;
    // SAFETY: cfg strings and cbs outlive the call (the shim copies cbs and the
    // C library copies name/mac/keyfile); ctx stays alive until Receiver::drop.
    let server = unsafe { ffi::mirror_server_start(&cfg, &cbs, &mut err) };
    if server.is_null() {
        // SAFETY: start failed, so no callback holds ctx.
        drop(unsafe { Box::from_raw(ctx) });
        return Err(error_message(err));
    }
    // SAFETY: server is a live handle.
    let port = unsafe { ffi::mirror_server_port(server) };
    log::info!("AirPlay slot {index} '{}' listening on {port}", slot.name);
    Ok(Receiver { server, ctx, port })
}

fn error_message(err: c_int) -> String {
    match err {
        ffi::MIRROR_ERR_BONJOUR_MISSING => {
            "Bonjour is not installed (needed so Apple devices can find this PC)".into()
        }
        ffi::MIRROR_ERR_DNSSD_REGISTER => "Bonjour service registration failed".into(),
        ffi::MIRROR_ERR_HTTPD => "Could not open a network port".into(),
        ffi::MIRROR_ERR_RAOP_INIT => "AirPlay server failed to initialise".into(),
        other => format!("AirPlay start failed (code {other})"),
    }
}

/// SAFETY (all callbacks): `user` is the SlotCtx pointer given to mirror_server_start,
/// valid until mirror_server_stop returns.
unsafe fn ctx<'a>(user: *mut c_void) -> &'a SlotCtx {
    unsafe { &*(user as *const SlotCtx) }
}

unsafe fn cstr(p: *const c_char) -> String {
    if p.is_null() { String::new() } else { unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned() }
}

unsafe extern "C" fn on_video(user: *mut c_void, data: *const u8, len: c_int, h265: c_int, ts: u64) {
    let c = unsafe { ctx(user) };
    if h265 != 0 || data.is_null() || len <= 0 {
        return;
    }
    let buf = unsafe { std::slice::from_raw_parts(data, len as usize) };
    if !c.video_started.swap(true, Ordering::SeqCst) {
        c.stream.reset();
        let is_new = c.hub.upsert(c.device_info());
        if is_new {
            (c.on_video_start)(&c.device_id);
        }
    }
    c.stream.push_video(ts, buf);
}

unsafe extern "C" fn on_audio(user: *mut c_void, data: *const u8, len: c_int, ct: c_uchar, _ts: u64) {
    let c = unsafe { ctx(user) };
    if data.is_null() || len <= 0 {
        return;
    }
    let buf = unsafe { std::slice::from_raw_parts(data, len as usize) };
    let mut a = c.audio.lock().unwrap_or_else(|e| e.into_inner());
    // recreate on codec change, or when the output device vanished (headphones unplugged)
    if a.as_ref().is_none_or(|s| s.codec_type() != ct || !s.is_alive()) {
        *a = AudioSink::for_airplay(ct, c.hub.volume(&c.device_id), c.stream.clone())
            .map_err(|e| log::warn!("AirPlay audio ct={ct} unavailable: {e}"))
            .ok();
    }
    if let Some(sink) = a.as_mut() {
        sink.push(buf);
    }
}

unsafe extern "C" fn on_event(user: *mut c_void, kind: c_int, arg: c_int) {
    let c = unsafe { ctx(user) };
    match kind {
        ffi::MIRROR_EVT_CONN_INIT => log::info!("{}: connection opened", c.device_id),
        ffi::MIRROR_EVT_CONN_DESTROY | ffi::MIRROR_EVT_TEARDOWN => c.disconnect(),
        ffi::MIRROR_EVT_CONN_RESET => {
            log::warn!("{}: connection reset ({arg})", c.device_id);
            c.disconnect();
        }
        ffi::MIRROR_EVT_VIDEO_RESET => c.stream.reset(),
        _ => {}
    }
}

unsafe extern "C" fn on_size(user: *mut c_void, w: c_int, h: c_int) {
    let c = unsafe { ctx(user) };
    let (w, h) = (w.max(0) as u32, h.max(0) as u32);
    // size is often reported before the first video packet creates the device
    *c.size.lock().unwrap_or_else(|e| e.into_inner()) = (w, h);
    c.hub.update(&c.device_id, |d| {
        d.width = w;
        d.height = h;
    });
}

unsafe extern "C" fn on_client(user: *mut c_void, _id: *const c_char, model: *const c_char, name: *const c_char) {
    let c = unsafe { ctx(user) };
    let (name, model) = unsafe { (cstr(name), cstr(model)) };
    *c.client_name.lock().unwrap_or_else(|e| e.into_inner()) = (name.clone(), model.clone());
    c.hub.update(&c.device_id, |d| {
        d.name = name;
        d.model = model;
    });
}

unsafe extern "C" fn on_volume(user: *mut c_void, db: c_float) {
    let c = unsafe { ctx(user) };
    if let Some(a) = c.audio.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        a.set_volume_db(db);
    }
}

unsafe extern "C" fn on_log(_user: *mut c_void, level: c_int, msg: *const c_char) {
    let m = unsafe { cstr(msg) };
    match level {
        ..=3 => log::error!("uxplay: {m}"),
        4 => log::warn!("uxplay: {m}"),
        5 | 6 => log::info!("uxplay: {m}"),
        _ => log::debug!("uxplay: {m}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn slot_ports_never_collide_across_all_slots() {
        let mut seen = HashSet::new();
        for i in 0..crate::settings::MAX_SLOTS {
            for p in slot_ports(i) {
                assert!(seen.insert(p), "port {p} reused (slot {i})");
            }
        }
    }

    #[test]
    fn slot_zero_matches_uxplay_defaults() {
        assert_eq!(slot_ports(0), [7000, 7100, 7011, 6001, 6000]);
    }
}
