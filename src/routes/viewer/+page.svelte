<script lang="ts">
  import { onMount } from "svelte";
  import { getCurrentWindow } from "@tauri-apps/api/window";
  import PinIcon from "@lucide/svelte/icons/pin";
  import MaximizeIcon from "@lucide/svelte/icons/maximize";
  import EyeOffIcon from "@lucide/svelte/icons/eye-off";
  import { getDevices, onDeviceDisconnected, onDevicesChanged, subscribeVideo, type DeviceInfo } from "$lib/api";
  import { H264Player, type PlayerStats } from "$lib/video/player";

  const deviceId = new URLSearchParams(location.search).get("id") ?? "";
  const win = getCurrentWindow();

  let canvas: HTMLCanvasElement;
  let device = $state<DeviceInfo | null>(null);
  let stats = $state<PlayerStats | null>(null);
  let connected = $state(true);
  let pinned = $state(false);
  // clean mode hides every overlay so OBS Window Capture gets only the phone image
  let clean = $state(false);
  let error = $state("");

  function applyDevice(list: DeviceInfo[]) {
    const d = list.find((x) => x.id === deviceId);
    if (!d) return;
    device = d;
    connected = true;
    // stable title = stable OBS window match
    win.setTitle(`Mirror - ${d.name}`);
  }

  onMount(() => {
    if (!H264Player.supported()) {
      error = "This system's WebView has no WebCodecs video decoder.";
      return;
    }
    let unsubVideo = () => {};
    // decoder died: start over from the backend's cached GOP (AirPlay rarely sends keyframes)
    const resubscribe = async () => {
      unsubVideo();
      unsubVideo = await subscribeVideo(deviceId, (buf) => player.push(buf));
    };
    const player = new H264Player(canvas, (s) => (stats = s), () => void resubscribe());
    const unsubs: Array<() => void> = [() => unsubVideo()];
    (async () => {
      applyDevice(await getDevices());
      unsubs.push(await onDevicesChanged(applyDevice));
      unsubs.push(
        await onDeviceDisconnected((id) => {
          if (id !== deviceId) return;
          connected = false;
          player.reset();
        }),
      );
      await resubscribe();
    })();

    const onKey = (e: KeyboardEvent) => {
      if (e.key === "h" || e.key === "H") clean = !clean;
      if (e.key === "f" || e.key === "F" || e.key === "F11") toggleFullscreen();
      if (e.key === "Escape") win.setFullscreen(false);
    };
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("keydown", onKey);
      unsubs.forEach((u) => u());
      player.close();
    };
  });

  async function togglePin() {
    pinned = !pinned;
    await win.setAlwaysOnTop(pinned);
  }

  async function toggleFullscreen() {
    await win.setFullscreen(!(await win.isFullscreen()));
  }
</script>

<div class="stage" data-clean={clean} ondblclick={toggleFullscreen} role="presentation">
  <canvas bind:this={canvas}></canvas>

  {#if error}
    <p class="notice">{error}</p>
  {:else if !connected}
    <p class="notice">{device?.name ?? "Device"} disconnected</p>
  {:else if !stats}
    <p class="notice">Waiting for video…</p>
  {/if}

  {#if !clean}
    <header class="bar" data-tauri-drag-region>
      <div class="min-w-0" data-tauri-drag-region>
        <p class="truncate text-sm font-medium" data-tauri-drag-region>{device?.name ?? deviceId}</p>
        <p class="font-mono text-[10px] text-white/60" data-tauri-drag-region>
          {stats ? `${stats.width}×${stats.height} · ${stats.fps} fps` : "—"}
        </p>
      </div>
      <div class="flex gap-1">
        <button class="icon" aria-pressed={pinned} aria-label="Always on top" title="Always on top" onclick={togglePin}><PinIcon /></button>
        <button class="icon" aria-label="Fullscreen (F)" title="Fullscreen (F)" onclick={toggleFullscreen}><MaximizeIcon /></button>
        <button class="icon" aria-label="Clean mode for OBS (H)" title="Clean mode for OBS — press H to show controls" onclick={() => (clean = true)}><EyeOffIcon /></button>
      </div>
    </header>
  {/if}
</div>

<style>
  :global(html, body) {
    background: #000;
    overflow: hidden;
  }
  .stage {
    position: fixed;
    inset: 0;
    display: grid;
    place-items: center;
    background: #000;
  }
  canvas {
    max-width: 100%;
    max-height: 100%;
    width: 100%;
    height: 100%;
    object-fit: contain;
  }
  .notice {
    position: absolute;
    color: rgb(255 255 255 / 0.6);
    font-size: 13px;
  }
  /* toolbar: revealed on hover only, so it never sits on the mirrored image while idle */
  .bar {
    position: absolute;
    inset: 0 0 auto 0;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    padding: 10px 12px 18px;
    color: #fff;
    background: linear-gradient(rgb(0 0 0 / 0.65), transparent);
    opacity: 0;
    transform: translateY(-4px);
    transition:
      opacity 200ms var(--ease-out),
      transform 200ms var(--ease-out);
  }
  .stage:hover .bar,
  .bar:focus-within {
    opacity: 1;
    transform: none;
  }
  .icon {
    display: grid;
    place-items: center;
    width: 30px;
    height: 30px;
    border-radius: 8px;
    color: rgb(255 255 255 / 0.8);
    transition:
      background-color 150ms ease,
      transform 120ms var(--ease-out);
  }
  .icon :global(svg) {
    width: 16px;
    height: 16px;
  }
  @media (hover: hover) and (pointer: fine) {
    .icon:hover {
      background: rgb(255 255 255 / 0.12);
    }
  }
  .icon:active {
    transform: scale(0.94);
  }
  .icon[aria-pressed="true"] {
    color: var(--live);
  }
  @media (prefers-reduced-motion: reduce) {
    .bar {
      transform: none;
    }
  }
</style>
