//! Android mirroring through scrcpy-server (protocol of scrcpy v5.0.1).
//!
//! Flow: push server jar -> `adb forward tcp:P localabstract:scrcpy_<scid>` ->
//! start server via `adb shell app_process` -> connect video then audio socket.
use std::io::{self, Read};
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::process::Child;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::adb::Adb;
use crate::audio::AudioSink;
use crate::stream::Stream;
use crate::hub::{DeviceInfo, Hub, Source};

/// Must equal the version of the bundled scrcpy-server (scripts/fetch-deps.sh).
pub const SCRCPY_VERSION: &str = "5.0.1";
const REMOTE_JAR: &str = "/data/local/tmp/scrcpy-server.jar";
const CODEC_H264: u32 = 0x6832_3634;
const CODEC_RAW: u32 = 0x0072_6177;
const RAW_AUDIO_RATE: u32 = 48_000;
const MAX_PACKET: u32 = 32 * 1024 * 1024;
const DEVICE_NAME_LEN: usize = 64;

const FLAG_SESSION: u64 = 1 << 63;
const FLAG_CONFIG: u64 = 1 << 62;
const FLAG_KEY: u64 = 1 << 61;
const PTS_MASK: u64 = FLAG_KEY - 1;

#[derive(Debug, PartialEq)]
pub enum Header {
    /// new capture session (rotation / resize)
    Session { width: u32, height: u32 },
    Media { config: bool, key: bool, pts_us: u64, size: u32 },
}

/// Parses the 12-byte header that precedes every packet on the video/audio socket.
pub fn parse_header(b: &[u8; 12]) -> Header {
    let flags = u64::from_be_bytes(b[0..8].try_into().unwrap());
    let tail = u32::from_be_bytes(b[8..12].try_into().unwrap());
    if flags & FLAG_SESSION != 0 {
        Header::Session { width: u32::from_be_bytes(b[4..8].try_into().unwrap()), height: tail }
    } else {
        Header::Media { config: flags & FLAG_CONFIG != 0, key: flags & FLAG_KEY != 0, pts_us: flags & PTS_MASK, size: tail }
    }
}

/// 31-bit random session id, formatted as the server expects (8 hex digits).
pub fn random_scid() -> String {
    use std::hash::BuildHasher;
    let r = std::collections::hash_map::RandomState::new().hash_one(Instant::now()) as u32;
    format!("{:08x}", r & 0x7fff_ffff)
}

pub fn device_id(serial: &str) -> String {
    format!("scrcpy-{serial}")
}

pub struct Session {
    stop: Arc<AtomicBool>,
    server: Arc<Mutex<Option<Child>>>,
}

impl Session {
    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(mut c) = self.server.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = c.kill(); // ends the shell; the server exits when its sockets close
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.stop();
    }
}

pub struct Options {
    pub max_size: u32,
    pub max_fps: u32,
    pub bit_rate: u32,
}

/// Starts mirroring `serial`; returns immediately, work happens on background threads.
pub fn start(
    adb: Adb,
    server_jar: PathBuf,
    serial: String,
    model: String,
    opts: Options,
    hub: Arc<Hub>,
    on_video_start: Arc<dyn Fn(&str) + Send + Sync>,
) -> Session {
    let stop = Arc::new(AtomicBool::new(false));
    let server = Arc::new(Mutex::new(None));
    let (stop2, server2) = (stop.clone(), server.clone());
    std::thread::Builder::new()
        .name(format!("scrcpy-{serial}"))
        .spawn(move || {
            let id = device_id(&serial);
            let res = run(&adb, &server_jar, &serial, &model, &opts, &hub, &id, &stop2, &server2, &*on_video_start);
            if let Err(e) = res {
                if !stop2.load(Ordering::SeqCst) {
                    log::warn!("scrcpy {serial}: {e}");
                    hub.error(&id, &e);
                }
            }
            if let Some(mut c) = server2.lock().unwrap_or_else(|e| e.into_inner()).take() {
                let _ = c.kill();
            }
            hub.remove(&id);
        })
        .expect("spawn scrcpy thread");
    Session { stop, server }
}

#[allow(clippy::too_many_arguments)]
fn run(
    adb: &Adb,
    jar: &PathBuf,
    serial: &str,
    model: &str,
    opts: &Options,
    hub: &Arc<Hub>,
    id: &str,
    stop: &AtomicBool,
    server: &Mutex<Option<Child>>,
    on_video_start: &(dyn Fn(&str) + Send + Sync),
) -> Result<(), String> {
    if !jar.exists() {
        return Err(format!("scrcpy-server missing at {}", jar.display()));
    }
    let jar_s = jar.to_string_lossy();
    adb.run_ok(&["-s", serial, "push", &jar_s, REMOTE_JAR]).map_err(|e| format!("push server: {e}"))?;

    let scid = random_scid();
    let socket = format!("localabstract:scrcpy_{scid}");
    let port = free_port()?;
    adb.run_ok(&["-s", serial, "forward", &format!("tcp:{port}"), &socket])
        .map_err(|e| format!("adb forward: {e}"))?;
    let _forward = ForwardGuard { adb: adb.clone(), serial: serial.to_string(), port };

    let args = [
        format!("scid={scid}"),
        "log_level=info".into(),
        "tunnel_forward=true".into(),
        "video_codec=h264".into(),
        "audio_codec=raw".into(),
        "control=false".into(),
        format!("max_size={}", opts.max_size),
        format!("max_fps={}", opts.max_fps),
        format!("video_bit_rate={}", opts.bit_rate),
    ];
    let mut cmd = adb.command();
    cmd.args(["-s", serial, "shell", &format!("CLASSPATH={REMOTE_JAR}"), "app_process", "/", "com.genymobile.scrcpy.Server", SCRCPY_VERSION]);
    cmd.args(&args);
    cmd.stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    *server.lock().unwrap_or_else(|e| e.into_inner()) = Some(cmd.spawn().map_err(|e| format!("start server: {e}"))?);

    // video socket: retry until the server listens (it answers with a dummy byte)
    let mut video = connect_with_dummy(port, stop)?;
    // the server accepts every socket before it writes the device meta
    let audio = TcpStream::connect(SocketAddr::from(([127, 0, 0, 1], port))).map_err(io_err)?;
    let mut name = [0u8; DEVICE_NAME_LEN];
    video.read_exact(&mut name).map_err(io_err)?;
    let name = String::from_utf8_lossy(&name).trim_end_matches('\0').to_string();

    let vcodec = read_u32(&mut video)?;
    if vcodec != CODEC_H264 {
        return Err(format!("unexpected video codec 0x{vcodec:08x}"));
    }
    hub.upsert(DeviceInfo {
        id: id.to_string(),
        source: Source::Scrcpy,
        receiver: serial.to_string(),
        name: if name.is_empty() { model.to_string() } else { name },
        model: model.to_string(),
        width: 0,
        height: 0,
    });
    on_video_start(id);

    let audio_thread = {
        let stop_flag = Arc::new(AtomicBool::new(false));
        let f = stop_flag.clone();
        let gain = hub.volume(id);
        let stream = hub.stream(id);
        let t = std::thread::spawn(move || {
            if let Err(e) = audio_loop(audio, gain, stream, &f) {
                log::info!("scrcpy audio ended: {e}");
            }
        });
        (t, stop_flag)
    };
    let res = video_loop(&mut video, hub, id, stop);
    audio_thread.1.store(true, Ordering::SeqCst);
    let _ = video.shutdown(std::net::Shutdown::Both);
    let _ = audio_thread.0.join();
    res
}

fn video_loop(video: &mut TcpStream, hub: &Hub, id: &str, stop: &AtomicBool) -> Result<(), String> {
    let stream = hub.stream(id);
    let mut config: Option<Vec<u8>> = None;
    let mut hdr = [0u8; 12];
    while !stop.load(Ordering::SeqCst) {
        video.read_exact(&mut hdr).map_err(io_err)?;
        match parse_header(&hdr) {
            Header::Session { width, height } => {
                stream.reset();
                hub.update(id, |d| {
                    d.width = width;
                    d.height = height;
                });
            }
            Header::Media { config: is_config, key, pts_us, size } => {
                if size > MAX_PACKET {
                    return Err(format!("packet too large ({size})"));
                }
                let mut buf = vec![0u8; size as usize];
                video.read_exact(&mut buf).map_err(io_err)?;
                if is_config {
                    // SPS/PPS arrive alone; glue them to the next keyframe like AirPlay does
                    config = Some(buf);
                    continue;
                }
                if key {
                    if let Some(c) = &config {
                        let mut joined = c.clone();
                        joined.extend_from_slice(&buf);
                        buf = joined;
                    }
                }
                stream.push_video(pts_us * 1000, &buf);
            }
        }
    }
    Ok(())
}

fn audio_loop(mut audio: TcpStream, gain: Arc<AtomicU32>, stream: Arc<Stream>, stop: &AtomicBool) -> Result<(), String> {
    let codec = read_u32(&mut audio)?;
    match codec {
        0 => return Err("device cannot capture audio (Android 11+ needed)".into()),
        1 => return Err("audio configuration error".into()),
        CODEC_RAW => {}
        other => return Err(format!("unexpected audio codec 0x{other:08x}")),
    }
    let mut sink = AudioSink::for_pcm_s16(RAW_AUDIO_RATE, gain.clone(), stream.clone())?;
    let mut hdr = [0u8; 12];
    while !stop.load(Ordering::SeqCst) {
        audio.read_exact(&mut hdr).map_err(io_err)?;
        if let Header::Media { config, size, .. } = parse_header(&hdr) {
            if size > MAX_PACKET {
                return Err("audio packet too large".into());
            }
            let mut buf = vec![0u8; size as usize];
            audio.read_exact(&mut buf).map_err(io_err)?;
            if !config {
                if !sink.is_alive() {
                    sink = AudioSink::for_pcm_s16(RAW_AUDIO_RATE, gain.clone(), stream.clone())?;
                }
                sink.push_pcm_s16(&buf);
            }
        }
    }
    Ok(())
}

fn connect_with_dummy(port: u16, stop: &AtomicBool) -> Result<TcpStream, String> {
    let deadline = Instant::now() + Duration::from_secs(10);
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    loop {
        if stop.load(Ordering::SeqCst) {
            return Err("stopped".into());
        }
        // with a forward tunnel, connect succeeds even before the server listens;
        // only the dummy byte proves the server is there
        if let Ok(mut s) = TcpStream::connect_timeout(&addr, Duration::from_secs(1)) {
            let mut b = [0u8; 1];
            if s.read_exact(&mut b).is_ok() {
                return Ok(s);
            }
        }
        if Instant::now() > deadline {
            return Err("server did not start (is USB debugging authorised?)".into());
        }
        std::thread::sleep(Duration::from_millis(150));
    }
}

fn read_u32(s: &mut TcpStream) -> Result<u32, String> {
    let mut b = [0u8; 4];
    s.read_exact(&mut b).map_err(io_err)?;
    Ok(u32::from_be_bytes(b))
}

fn free_port() -> Result<u16, String> {
    let l = std::net::TcpListener::bind("127.0.0.1:0").map_err(io_err)?;
    Ok(l.local_addr().map_err(io_err)?.port())
}

fn io_err(e: io::Error) -> String {
    if e.kind() == io::ErrorKind::UnexpectedEof { "device disconnected".into() } else { e.to_string() }
}

struct ForwardGuard {
    adb: Adb,
    serial: String,
    port: u16,
}

impl Drop for ForwardGuard {
    fn drop(&mut self) {
        let _ = self.adb.run(&["-s", &self.serial, "forward", "--remove", &format!("tcp:{}", self.port)]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_session_packet() {
        let mut b = [0u8; 12];
        b[0] = 0x80;
        b[4..8].copy_from_slice(&1080u32.to_be_bytes());
        b[8..12].copy_from_slice(&2400u32.to_be_bytes());
        assert_eq!(parse_header(&b), Header::Session { width: 1080, height: 2400 });
    }

    #[test]
    fn parses_media_flags_and_pts() {
        let flags = FLAG_KEY | 123_456u64;
        let mut b = [0u8; 12];
        b[0..8].copy_from_slice(&flags.to_be_bytes());
        b[8..12].copy_from_slice(&777u32.to_be_bytes());
        assert_eq!(parse_header(&b), Header::Media { config: false, key: true, pts_us: 123_456, size: 777 });

        b[0..8].copy_from_slice(&FLAG_CONFIG.to_be_bytes());
        assert!(matches!(parse_header(&b), Header::Media { config: true, key: false, pts_us: 0, .. }));
    }

    #[test]
    fn scid_is_31_bit_hex() {
        let s = random_scid();
        assert_eq!(s.len(), 8);
        assert!(u32::from_str_radix(&s, 16).unwrap() <= 0x7fff_ffff);
    }
}
