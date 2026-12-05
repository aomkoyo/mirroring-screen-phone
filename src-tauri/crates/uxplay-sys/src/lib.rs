//! Raw FFI for `shim/mirror_shim.h`. The safe wrapper lives in the app crate.
#![allow(non_camel_case_types)]

use std::os::raw::{c_char, c_float, c_int, c_uchar, c_ushort, c_void};

pub const MIRROR_EVT_CONN_INIT: c_int = 1;
pub const MIRROR_EVT_CONN_DESTROY: c_int = 2;
pub const MIRROR_EVT_CONN_RESET: c_int = 3;
pub const MIRROR_EVT_VIDEO_RESET: c_int = 4;
pub const MIRROR_EVT_TEARDOWN: c_int = 5;

pub const MIRROR_ERR_NONE: c_int = 0;
pub const MIRROR_ERR_ARGS: c_int = 1;
pub const MIRROR_ERR_RAOP_INIT: c_int = 2;
pub const MIRROR_ERR_HTTPD: c_int = 3;
pub const MIRROR_ERR_DNSSD: c_int = 4;
pub const MIRROR_ERR_BONJOUR_MISSING: c_int = 5;
pub const MIRROR_ERR_DNSSD_REGISTER: c_int = 6;

#[repr(C)]
pub struct mirror_server_t {
    _private: [u8; 0],
}

#[repr(C)]
pub struct mirror_callbacks_t {
    pub user: *mut c_void,
    pub on_video: Option<unsafe extern "C" fn(*mut c_void, *const u8, c_int, c_int, u64)>,
    pub on_audio: Option<unsafe extern "C" fn(*mut c_void, *const u8, c_int, c_uchar, u64)>,
    pub on_event: Option<unsafe extern "C" fn(*mut c_void, c_int, c_int)>,
    pub on_size: Option<unsafe extern "C" fn(*mut c_void, c_int, c_int)>,
    pub on_client:
        Option<unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char, *const c_char)>,
    pub on_volume: Option<unsafe extern "C" fn(*mut c_void, c_float)>,
    pub on_log: Option<unsafe extern "C" fn(*mut c_void, c_int, *const c_char)>,
}

#[repr(C)]
pub struct mirror_config_t {
    pub name: *const c_char,
    pub mac: *const c_char,
    pub keyfile: *const c_char,
    pub width: c_int,
    pub height: c_int,
    pub fps: c_int,
    pub log_level: c_int,
    pub tcp_rtsp_port: c_ushort,
    pub tcp_mirror_port: c_ushort,
    pub udp_timing_port: c_ushort,
    pub udp_control_port: c_ushort,
    pub udp_data_port: c_ushort,
}

extern "C" {
    pub fn mirror_server_start(
        cfg: *const mirror_config_t,
        cbs: *const mirror_callbacks_t,
        err: *mut c_int,
    ) -> *mut mirror_server_t;
    pub fn mirror_server_port(s: *const mirror_server_t) -> c_ushort;
    pub fn mirror_server_stop(s: *mut mirror_server_t);
}

/// Opaque FFmpeg AirPlay audio decoder (shim/audio_decoder.h).
#[repr(C)]
pub struct audio_decoder {
    _private: [u8; 0],
}

#[repr(C)]
pub struct decoded_audio {
    pub data: *mut u8,
    pub data_size: usize,
    pub samples: c_int,
    pub channels: c_int,
    pub sample_rate: c_int,
    pub pts: u64,
}

extern "C" {
    pub fn audio_decoder_create() -> *mut audio_decoder;
    pub fn audio_decoder_destroy(dec: *mut audio_decoder);
    pub fn audio_decoder_set_format(dec: *mut audio_decoder, ct: c_uchar) -> bool;
    pub fn audio_decoder_decode(
        dec: *mut audio_decoder,
        data: *const u8,
        size: usize,
        pts: u64,
        out: *mut decoded_audio,
    ) -> bool;
}
