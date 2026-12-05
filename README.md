# Mirroring Screen Phone

A desktop app that shows your phone's screen on your computer.

- **iPhone / iPad**: built-in AirPlay Screen Mirroring. You can run several receivers at once, one device each.
- **Android**: scrcpy over USB or Wi-Fi debugging (adb and scrcpy-server are bundled). Miracast on Windows is planned.
- Each device opens in its own viewer window. Clean mode hides the controls, so OBS can capture the window.

It is built with [Tauri v2](https://v2.tauri.app/) (Rust + Svelte 5 + Tailwind + shadcn-svelte). It is a fork of [obs-airplay-receiver](https://github.com/aomkoyo/obs-airplay-receiver), the original OBS plugin, and its git history is kept.

## Status

| Feature | Windows | macOS | Linux |
| --- | --- | --- | --- |
| AirPlay mirroring (video + audio) | ✅ | planned | planned |
| Multiple AirPlay receivers | ✅ | planned | planned |
| Android via scrcpy (video + audio) | ✅ (not yet tested on a device) | planned | planned |
| Android via Miracast | planned | n/a (macOS has no Wi-Fi Direct API) | n/a |
| Recording (.mkv) | ✅ | planned | planned |
| GPU / CPU decoding, sharpening, per-device volume | ✅ | planned | planned |

## Using it

1. Start the app. The first receiver ("`<PC name>` Mirror") starts advertising at once.
2. On the iPhone, open Control Center → **Screen Mirroring** and pick the receiver.
3. A viewer window opens. Hover over it for the controls:
   - pin it always-on-top
   - make it fullscreen (`F` or double-click)
   - turn on **clean mode** (`H`), which hides the controls
4. **Viewer keys**: `R` record, `M` mute, `S` latency stats, `H` clean mode, `F` fullscreen. The bottom bar has volume and sharpness sliders.
5. **Recording** saves to `Videos/Mirroring Screen Phone/<device> <date>.mkv`. Video is copied without re-encoding, and audio is 48 kHz PCM. To get MP4, run `ffmpeg -i in.mkv -c:v copy -c:a aac out.mp4`. AirPlay sends a keyframe only when mirroring starts, so seeking inside an AirPlay recording can show smeared frames until playback reaches the next keyframe.
6. **OBS**: add a *Window Capture* source and pick the window titled `Mirror - <device>`. Set **Capture Method** to *Windows 10 (1903 and up)*. The BitBlt method captures WebView windows as black. A minimized window is not captured.

### Android

1. On the phone, open Settings → About phone and tap **Build number** 7 times. Then open Developer options and turn on **USB debugging**.
2. Plug the phone in and accept the "Allow USB debugging" prompt. The phone appears under **Android**. Click **Mirror**.
3. For Wi-Fi: on Android 11+ use Wireless debugging. On older phones, connect once over USB, run `adb tcpip 5555`, unplug, and enter `<phone IP>:5555` in the app.
4. Audio needs Android 11 or later. Older phones mirror video only.

Settings → *Video decoding* chooses **Auto** (GPU, falling back to CPU), **GPU** or **CPU** (for PCs without a usable GPU). *Android bitrate* sets the scrcpy encoder bitrate.

### Requirements (Windows)

- Windows 10/11 x64. The WebView2 runtime ships with Windows 11.
- **Apple Bonjour**, which lets Apple devices find the PC. It is installed with iTunes and with [Bonjour Print Services](https://support.apple.com/kb/DL999).
- The firewall must allow the app on private networks. Windows asks the first time the app runs. Slot *n* uses TCP `7000+10n` and `7100+10n`, and UDP `6000+10n`, `6001+10n` and `7011+10n`.

## Building

You need Rust (stable), Node 22 with pnpm, VS Build Tools 2022 (C++ workload) and OpenSSL 3+. Get OpenSSL from `scoop install openssl` or set `OPENSSL_DIR`.

```bash
pnpm install
bash scripts/fetch-deps.sh   # FFmpeg 7.1 LGPL SDK, adb, scrcpy-server -> src-tauri/deps
pnpm tauri dev               # run
pnpm tauri build             # NSIS installer (also built by CI: .github/workflows/build.yml)
```

Tests: `pnpm test` (frontend) and `cargo test` in `src-tauri/` (Rust, including a link test of the native libs).

### Layout

- `src-tauri/crates/uxplay-sys/` builds a vendored and pre-patched copy of [UxPlay](https://github.com/FDH2/UxPlay) v1.73.6, plus libplist 2.7.0 and pthreads-win32, using the `cc` crate. No CMake is needed. It also contains `shim/mirror_shim.c`, a small C facade, and `shim/audio_decoder.c`, the FFmpeg AAC-ELD/ALAC decoder from the OBS plugin.
- `src-tauri/src/` holds the Rust side:
  - the AirPlay slots
  - the stream hub, which sends H.264 to the viewers over a Tauri channel
  - cpal audio
  - settings
- `src/` holds the Svelte UI. The viewer decodes H.264 with **WebCodecs**.

## License

GPL-3.0-or-later, because the app links UxPlay (GPL-3.0). Bundled FFmpeg is LGPL. libplist is LGPL-2.1. pthreads-win32 is LGPL.

## Credits

[UxPlay](https://github.com/FDH2/UxPlay) · [scrcpy](https://github.com/Genymobile/scrcpy) (server, Apache-2.0) · Android platform-tools (adb) · [mika314/obs-airplay](https://github.com/mika314/obs-airplay) · [FFmpeg](https://ffmpeg.org/) · [libplist](https://github.com/libimobiledevice/libplist) · [OpenSSL](https://www.openssl.org/) · [Tauri](https://tauri.app/) · [shadcn-svelte](https://shadcn-svelte.com/)
