<script lang="ts">
  import { onMount } from "svelte";
  import { currentMonitor, getCurrentWindow, PhysicalPosition, PhysicalSize } from "@tauri-apps/api/window";
  import RatioIcon from "@lucide/svelte/icons/ratio";
  import ExpandIcon from "@lucide/svelte/icons/expand";
  import { ASPECT_LABEL, ASPECT_MODES, aspectRatio, reshape, snapResize, type AspectMode, type Size } from "$lib/video/aspect";
  import PinIcon from "@lucide/svelte/icons/pin";
  import MaximizeIcon from "@lucide/svelte/icons/maximize";
  import EyeOffIcon from "@lucide/svelte/icons/eye-off";
  import Volume2Icon from "@lucide/svelte/icons/volume-2";
  import VolumeXIcon from "@lucide/svelte/icons/volume-x";
  import SparklesIcon from "@lucide/svelte/icons/sparkles";
  import GaugeIcon from "@lucide/svelte/icons/gauge";
  import CircleIcon from "@lucide/svelte/icons/circle";
  import SquareIcon from "@lucide/svelte/icons/square";
  import { revealItemInDir } from "@tauri-apps/plugin-opener";
  import { invoke } from "@tauri-apps/api/core";
  import {
    getDevices,
    getSettings,
    onDeviceDisconnected,
    onDevicesChanged,
    onSettingsChanged,
    onRecordingStopped,
    recordingPath,
    startRecording,
    stopRecording,
    setVolume,
    subscribeVideo,
    type DeviceInfo,
  } from "$lib/api";
  import { H264Player, type PlayerStats } from "$lib/video/player";
  import { formatReport } from "$lib/video/latency";

  const deviceId = new URLSearchParams(location.search).get("id") ?? "";
  const win = getCurrentWindow();
  const PREFS_KEY = `viewer:${deviceId}`;
  const LATENCY_LOG_MS = 5000;

  interface Prefs {
    volume: number;
    muted: boolean;
    sharpness: number;
    aspect: AspectMode;
  }
  const prefs = $state<Prefs>({ volume: 1, muted: false, sharpness: 0, aspect: "free", ...loadPrefs() });

  function loadPrefs(): Partial<Prefs> {
    try {
      return JSON.parse(localStorage.getItem(PREFS_KEY) ?? "{}");
    } catch {
      return {};
    }
  }

  let flatCanvas: HTMLCanvasElement;
  let glCanvas: HTMLCanvasElement;
  let player: H264Player | null = null;
  let showStats = $state(false);
  let device = $state<DeviceInfo | null>(null);
  let stats = $state<PlayerStats | null>(null);
  let connected = $state(true);
  let pinned = $state(false);
  // clean mode hides every overlay so OBS Window Capture gets only the phone image
  let clean = $state(false);
  let error = $state("");
  // joined mid-stream after the frame cache overflowed: picture is corrupt until a new keyframe
  let stale = $state(false);
  // recording: start time (ms) while active
  let recSince = $state<number | null>(null);
  let recNow = $state(0);
  let recNote = $state("");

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
      const sub = await subscribeVideo(deviceId, (buf) => player?.push(buf));
      unsubVideo = sub.unsubscribe;
      stale = !sub.complete;
    };
    const p = new H264Player(
      { flat: flatCanvas, gl: glCanvas },
      (s) => (stats = s),
      () => void resubscribe(),
    );
    player = p;
    const unsubs: Array<() => void> = [() => unsubVideo()];
    let lastLog = 0;
    $effect.root(() => {
      $effect(() => {
        const s = stats;
        if (!s?.latency || performance.now() - lastLog < LATENCY_LOG_MS) return;
        lastLog = performance.now();
        void invoke("report_latency", { deviceId, summary: `${formatReport(s.latency)} | in ${s.pps} pkt/s, out ${s.fps} fps | ${s.hardware ? "gpu" : "cpu"} decode` });
      });
    });
    (async () => {
      const settings = await getSettings();
      p.setMode(settings.decoder);
      unsubs.push(await onSettingsChanged((s) => p.setMode(s.decoder)));
      applyDevice(await getDevices());
      if (await recordingPath(deviceId)) recSince = Date.now(); // window reloaded mid-recording
      unsubs.push(await onRecordingStopped((id) => id === deviceId && (recSince = null)));
      unsubs.push(await onDevicesChanged(applyDevice));
      unsubs.push(
        await onDeviceDisconnected((id) => {
          if (id !== deviceId) return;
          connected = false;
          stale = false; // the next session starts with a fresh keyframe
          p.reset();
        }),
      );
      await resubscribe();
    })();

    const onKey = (e: KeyboardEvent) => {
      if (e.key === "h" || e.key === "H") clean = !clean;
      if (e.key === "f" || e.key === "F" || e.key === "F11") toggleFullscreen();
      if (e.key === "Escape") win.setFullscreen(false);
      if (e.key === "m" || e.key === "M") prefs.muted = !prefs.muted;
      if (e.key === "s" || e.key === "S") showStats = !showStats;
      if (e.key === "r" || e.key === "R") void toggleRecording();
      if (e.key === "a" || e.key === "A") cycleAspect();
      if (e.key === "z" || e.key === "Z") void fitToScreen();
    };
    window.addEventListener("keydown", onKey);
    // aspect lock: after the user stops dragging, snap the other dimension to the ratio
    let settled: Size | null = null;
    let snapTimer: ReturnType<typeof setTimeout> | undefined;
    void win.innerSize().then((s) => (settled = s));
    void win
      .onResized(({ payload }) => {
        clearTimeout(snapTimer);
        snapTimer = setTimeout(async () => {
          const prev = settled ?? payload;
          settled = payload;
          const r = currentRatio();
          if (!r || (await win.isFullscreen())) return;
          const next = snapResize(prev, payload, r);
          if (next) {
            settled = next;
            await win.setSize(new PhysicalSize(next.width, next.height));
          }
        }, SNAP_DELAY_MS);
      })
      .then((u) => unsubs.push(u));
    return () => {
      window.removeEventListener("keydown", onKey);
      unsubs.forEach((u) => u());
      p.close();
      player = null;
    };
  });

  // apply + persist viewer prefs whenever they change
  $effect(() => {
    const v = prefs.muted ? 0 : prefs.volume;
    void setVolume(deviceId, v);
    player?.setSharpness(prefs.sharpness);
    localStorage.setItem(PREFS_KEY, JSON.stringify(prefs));
  });

  const glActive = $derived(prefs.sharpness > 0 && stats !== null);

  const SNAP_DELAY_MS = 150;
  const currentRatio = () =>
    aspectRatio(prefs.aspect, stats ?? undefined);

  /** Largest client size at the ratio that fits the monitor's work area, centred. */
  async function fitToScreen() {
    const mon = await currentMonitor();
    if (!mon || (await win.isFullscreen())) return;
    const inner = await win.innerSize();
    const outer = await win.outerSize();
    const frame = { width: outer.width - inner.width, height: outer.height - inner.height };
    const area = mon.workArea ?? { position: mon.position, size: mon.size };
    const max = { width: area.size.width - frame.width, height: area.size.height - frame.height };
    // free mode fits the phone's own shape
    const r = currentRatio() ?? aspectRatio("device", stats ?? undefined) ?? inner.width / inner.height;
    const next = reshape({ width: max.width * max.height, height: 1 }, r, max);
    await win.setSize(new PhysicalSize(next.width, next.height));
    await win.setPosition(
      new PhysicalPosition(
        area.position.x + Math.round((area.size.width - next.width - frame.width) / 2),
        area.position.y + Math.round((area.size.height - next.height - frame.height) / 2),
      ),
    );
  }

  function cycleAspect() {
    prefs.aspect = ASPECT_MODES[(ASPECT_MODES.indexOf(prefs.aspect) + 1) % ASPECT_MODES.length];
  }

  // ratio changed (new choice, or the phone rotated in "Fit phone"): reshape the window now
  let lastRatio: number | null = null;
  $effect(() => {
    const r = currentRatio();
    if (r === null || r === lastRatio) return;
    lastRatio = r;
    void (async () => {
      if (await win.isFullscreen()) return;
      const mon = await currentMonitor();
      const max = mon?.workArea?.size ?? mon?.size;
      const next = reshape(await win.innerSize(), r, max);
      await win.setSize(new PhysicalSize(next.width, next.height));
    })();
  });

  async function togglePin() {
    pinned = !pinned;
    await win.setAlwaysOnTop(pinned);
  }

  const pad = (n: number) => String(n).padStart(2, "0");

  async function toggleRecording() {
    recNote = "";
    try {
      if (recSince !== null) {
        recSince = null;
        const path = await stopRecording(deviceId);
        if (path) {
          recNote = "Saved";
          await revealItemInDir(path);
        }
        return;
      }
      if (!stats) return;
      const d = new Date();
      const stamp = `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}-${pad(d.getMinutes())}-${pad(d.getSeconds())}`;
      const name = `${(device?.name ?? "Mirror").replace(/[<>:"/\\|?*\u0000-\u001f]/g, "")} ${stamp}`;
      await startRecording(deviceId, name, stats.width, stats.height);
      recSince = Date.now();
    } catch (e) {
      recSince = null;
      recNote = String(e);
    }
  }

  $effect(() => {
    if (recSince === null) return;
    recNow = Date.now();
    const t = setInterval(() => (recNow = Date.now()), 1000);
    return () => clearInterval(t);
  });

  const recElapsed = $derived.by(() => {
    if (recSince === null) return "";
    const s = Math.max(0, Math.floor((recNow - recSince) / 1000));
    return `${pad(Math.floor(s / 60))}:${pad(s % 60)}`;
  });

  async function toggleFullscreen() {
    await win.setFullscreen(!(await win.isFullscreen()));
  }
</script>

<div class="stage" data-clean={clean} ondblclick={toggleFullscreen} role="presentation">
  <canvas bind:this={flatCanvas} hidden={glActive}></canvas>
  <canvas bind:this={glCanvas} hidden={!glActive}></canvas>

  {#if stale && !clean}
    <p class="stale" role="status">Picture may look broken: stop and restart Screen Mirroring on the phone to refresh it.</p>
  {/if}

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
          {stats ? `${stats.width}×${stats.height} · ${stats.fps} fps · ${stats.hardware ? "GPU" : "CPU"}` : "—"}
        </p>
      </div>
      <div class="flex items-center gap-1">
        {#if recNote}<span class="max-w-40 truncate text-[11px] text-white/70" title={recNote}>{recNote}</span>{/if}
        <button
          class="icon rec"
          data-on={recSince !== null}
          disabled={!stats && recSince === null}
          aria-label={recSince !== null ? "Stop recording (R)" : "Record (R)"}
          title={recSince !== null ? "Stop recording (R)" : "Record to Videos/Mirroring Screen Phone (R)"}
          onclick={toggleRecording}
        >
          {#if recSince !== null}<SquareIcon />{:else}<CircleIcon />{/if}
        </button>
        <button
          class="icon aspect"
          aria-label={`Aspect ratio: ${ASPECT_LABEL[prefs.aspect]} (A)`}
          title={`Lock window shape: ${ASPECT_LABEL[prefs.aspect]} — click to change (A)`}
          aria-pressed={prefs.aspect !== "free"}
          onclick={cycleAspect}
        >
          <RatioIcon /><span>{ASPECT_LABEL[prefs.aspect]}</span>
        </button>
        <button class="icon" aria-label="Fit to screen (Z)" title="Fit to screen (Z)" onclick={fitToScreen}><ExpandIcon /></button>
        <button class="icon" aria-pressed={pinned} aria-label="Always on top" title="Always on top" onclick={togglePin}><PinIcon /></button>
        <button class="icon" aria-label="Fullscreen (F)" title="Fullscreen (F)" onclick={toggleFullscreen}><MaximizeIcon /></button>
        <button class="icon" aria-pressed={showStats} aria-label="Latency stats (S)" title="Latency stats (S)" onclick={() => (showStats = !showStats)}><GaugeIcon /></button>
        <button class="icon" aria-label="Clean mode for OBS (H)" title="Clean mode for OBS — press H to show controls" onclick={() => (clean = true)}><EyeOffIcon /></button>
      </div>
    </header>

    <footer class="bar bottom">
      <button
        class="icon"
        aria-pressed={prefs.muted}
        aria-label={prefs.muted ? "Unmute (M)" : "Mute (M)"}
        title={prefs.muted ? "Unmute (M)" : "Mute (M)"}
        onclick={() => (prefs.muted = !prefs.muted)}
      >
        {#if prefs.muted || prefs.volume === 0}<VolumeXIcon />{:else}<Volume2Icon />{/if}
      </button>
      <input class="range" type="range" min="0" max="1" step="0.01" bind:value={prefs.volume} aria-label="Volume" />
      <span class="w-8 font-mono text-[10px] text-white/60">{Math.round((prefs.muted ? 0 : prefs.volume) * 100)}</span>
      <span class="ml-auto"><SparklesIcon class="size-4 text-white/70" aria-hidden="true" /></span>
      <input class="range" type="range" min="0" max="1.5" step="0.05" bind:value={prefs.sharpness} aria-label="Sharpness" title="Sharpness (needs WebGL)" />
      <span class="w-8 font-mono text-[10px] text-white/60">{prefs.sharpness === 0 ? "off" : prefs.sharpness.toFixed(2)}</span>
    </footer>
  {/if}

  {#if recSince !== null && !clean}
    <p class="rec-badge" aria-live="polite"><span></span>REC {recElapsed}</p>
  {/if}

  {#if showStats && stats?.latency && !clean}
    {@const l = stats.latency}
    <dl class="stats">
      <dt>ipc</dt><dd>{l.ipc.avg.toFixed(1)} <span>/ {l.ipc.max.toFixed(0)}</span></dd>
      <dt>decode</dt><dd>{l.decode.avg.toFixed(1)} <span>/ {l.decode.max.toFixed(0)}</span></dd>
      <dt>paint</dt><dd>{l.paint.avg.toFixed(1)} <span>/ {l.paint.max.toFixed(0)}</span></dd>
      <dt>total</dt><dd>{l.total.avg.toFixed(1)} <span>/ {l.total.max.toFixed(0)} ms</span></dd>
    </dl>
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
  canvas[hidden] {
    display: none;
  }
  .bar.bottom {
    inset: auto 0 0 0;
    justify-content: flex-start;
    padding: 18px 12px 10px;
    background: linear-gradient(transparent, rgb(0 0 0 / 0.65));
    transform: translateY(4px);
  }
  .range {
    width: 96px;
    accent-color: var(--live);
  }
  .stats {
    position: absolute;
    top: 56px;
    right: 12px;
    display: grid;
    grid-template-columns: auto auto;
    gap: 2px 12px;
    padding: 8px 10px;
    border-radius: 8px;
    background: rgb(0 0 0 / 0.7);
    color: #fff;
    font: 11px/1.4 var(--font-mono, monospace);
    pointer-events: none;
  }
  .stats dt {
    color: rgb(255 255 255 / 0.6);
  }
  .stats dd {
    text-align: right;
  }
  .stats span {
    color: rgb(255 255 255 / 0.45);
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
  .icon.rec[data-on="true"] {
    color: #ff4d4f;
  }
  .icon.rec[data-on="true"] :global(svg) {
    fill: currentColor;
  }
  .icon.aspect {
    display: flex;
    gap: 4px;
    width: auto;
    padding: 0 8px;
    font: 11px/1 var(--font-mono, monospace);
    white-space: nowrap;
  }
  .icon:disabled {
    opacity: 0.4;
  }
  /* stays visible while recording (unlike the hover toolbar) so it is never forgotten */
  .stale {
    position: absolute;
    bottom: 56px;
    left: 50%;
    translate: -50% 0;
    max-width: calc(100% - 24px);
    padding: 6px 12px;
    border-radius: 8px;
    background: rgb(0 0 0 / 0.75);
    color: #fff;
    font-size: 12px;
    text-align: center;
  }
  .rec-badge {
    position: absolute;
    top: 10px;
    left: 50%;
    translate: -50% 0;
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 3px 8px;
    border-radius: 999px;
    background: rgb(0 0 0 / 0.6);
    color: #fff;
    font: 11px/1.4 var(--font-mono, monospace);
    pointer-events: none;
  }
  .rec-badge span {
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: #ff4d4f;
  }
  @media (prefers-reduced-motion: reduce) {
    .bar {
      transform: none;
    }
  }
</style>
