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
export const openViewer = (deviceId: string) => invoke<void>("open_viewer", { deviceId });

export function subscribeVideo(deviceId: string, onPacket: (buf: ArrayBuffer) => void): Promise<void> {
  const ch = new Channel<ArrayBuffer>();
  ch.onmessage = onPacket;
  return invoke("subscribe_video", { deviceId, onPacket: ch });
}

export const onDevicesChanged = (cb: (d: DeviceInfo[]) => void): Promise<UnlistenFn> =>
  listen<DeviceInfo[]>("devices-changed", (e) => cb(e.payload));

export const onDeviceDisconnected = (cb: (id: string) => void): Promise<UnlistenFn> =>
  listen<string>("device-disconnected", (e) => cb(e.payload));
