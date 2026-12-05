// Typed wrappers around the Rust commands/events (src-tauri/src/lib.rs).
import { Channel, invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

export type Source = "airplay" | "scrcpy" | "miracast";

export interface DeviceInfo {
  id: string;
  source: Source;
  receiver: string;
  name: string;
  model: string;
  width: number;
  height: number;
}

export interface AirplaySlot {
  name: string;
  enabled: boolean;
  mac: string;
}

export interface Settings {
  airplaySlots: AirplaySlot[];
  width: number;
  height: number;
  fps: number;
  autoOpenViewer: boolean;
  /** viewer video decoder: GPU with CPU fallback, GPU only, or CPU only */
  decoder: "auto" | "gpu" | "cpu";
  androidBitrateMbps: number;
}

export type SlotStatus =
  | { state: "stopped" }
  | { state: "running"; port: number }
  | { state: "error"; message: string };

export const getSettings = () => invoke<Settings>("get_settings");
export const saveSettings = (settings: Settings) => invoke<SlotStatus[]>("save_settings", { settings });
export const newMac = () => invoke<string>("new_mac");
export const getSlotStatus = () => invoke<SlotStatus[]>("get_slot_status");
export const getDevices = () => invoke<DeviceInfo[]>("get_devices");
export const setVolume = (deviceId: string, volume: number) => invoke<void>("set_volume", { deviceId, volume });
export const openViewer = (deviceId: string) => invoke<void>("open_viewer", { deviceId });

/** Resolves to an unsubscribe function. The backend replays the current GOP first. */
/** `complete` is false when the backend's frame cache overflowed: the picture will be
 *  corrupt until the phone sends a new keyframe (for AirPlay: restart mirroring). */
export async function subscribeVideo(
  deviceId: string,
  onPacket: (buf: ArrayBuffer) => void,
): Promise<{ unsubscribe: () => void; complete: boolean }> {
  const ch = new Channel<ArrayBuffer>();
  ch.onmessage = onPacket;
  const { id, complete } = await invoke<{ id: number; complete: boolean }>("subscribe_video", { deviceId, onPacket: ch });
  return {
    complete,
    unsubscribe: () => {
      ch.onmessage = () => {};
      void invoke("unsubscribe_video", { deviceId, id });
    },
  };
}

export const onDevicesChanged = (cb: (d: DeviceInfo[]) => void): Promise<UnlistenFn> =>
  listen<DeviceInfo[]>("devices-changed", (e) => cb(e.payload));

export const onDeviceDisconnected = (cb: (id: string) => void): Promise<UnlistenFn> =>
  listen<string>("device-disconnected", (e) => cb(e.payload));

export interface AndroidDevice {
  serial: string;
  /** "device" | "unauthorized" | "offline" | ... */
  state: string;
  model: string;
}

export const androidDevices = () => invoke<AndroidDevice[]>("android_devices");
export const androidSessions = () => invoke<string[]>("android_sessions");
export const androidStart = (serial: string, model: string) => invoke<void>("android_start", { serial, model });
export const androidStop = (serial: string) => invoke<void>("android_stop", { serial });
export const adbConnect = (address: string) => invoke<string>("adb_connect", { address });

export const onDeviceError = (cb: (e: { id: string; message: string }) => void) =>
  listen<{ id: string; message: string }>("device-error", (e) => cb(e.payload));

export const onSettingsChanged = (cb: (s: Settings) => void): Promise<UnlistenFn> =>
  listen<Settings>("settings-changed", (e) => cb(e.payload));

/** Starts an .mkv recording in <Videos>/Mirroring Screen Phone; resolves to the file path. */
export const startRecording = (deviceId: string, fileName: string, width: number, height: number) =>
  invoke<string>("start_recording", { deviceId, fileName, width, height });
export const stopRecording = (deviceId: string) => invoke<string | null>("stop_recording", { deviceId });
export const recordingPath = (deviceId: string) => invoke<string | null>("recording_path", { deviceId });
export const onRecordingStopped = (cb: (id: string) => void): Promise<UnlistenFn> =>
  listen<{ id: string }>("recording-stopped", (e) => cb(e.payload.id));

export interface Check {
  id: string;
  label: string;
  status: "ok" | "warn" | "missing";
  detail: string;
  /** fix button label, when the app can fix it */
  fix: string | null;
}
export const systemCheck = () => invoke<Check[]>("system_check");
/** May show a Windows admin (UAC) prompt. */
export const systemFix = (id: string) => invoke<void>("system_fix", { id });
