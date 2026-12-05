<script lang="ts">
  import { onMount } from "svelte";
  import { toast } from "svelte-sonner";
  import { Button } from "$lib/components/ui/button/index.js";
  import { Input } from "$lib/components/ui/input/index.js";
  import { Switch } from "$lib/components/ui/switch/index.js";
  import { Toaster } from "$lib/components/ui/sonner/index.js";
  import SystemCheck from "$lib/components/SystemCheck.svelte";
  import AndroidPanel from "$lib/components/AndroidPanel.svelte";
  import PlusIcon from "@lucide/svelte/icons/plus";
  import XIcon from "@lucide/svelte/icons/x";
  import MonitorUpIcon from "@lucide/svelte/icons/monitor-up";
  import SmartphoneIcon from "@lucide/svelte/icons/smartphone";
  import {
    getDevices,
    getSettings,
    getSlotStatus,
    newMac,
    onDevicesChanged,
    openViewer,
    saveSettings,
    type DeviceInfo,
    type Settings,
    type SlotStatus,
  } from "$lib/api";

  const MAX_SLOTS = 8;
  const PRESETS = [
    { label: "720p", w: 1280, h: 720 },
    { label: "1080p", w: 1920, h: 1080 },
    { label: "1440p", w: 2560, h: 1440 },
  ];

  const DECODERS = [
    { value: "auto", label: "Auto", hint: "GPU, switching to CPU if the GPU decoder fails." },
    { value: "gpu", label: "GPU", hint: "Hardware decoding only: lowest CPU use." },
    { value: "cpu", label: "CPU", hint: "Software decoding, for PCs without a working GPU." },
  ] as const;

  let saved = $state<Settings | null>(null);
  let draft = $state<Settings | null>(null);
  let statuses = $state<SlotStatus[]>([]);
  let devices = $state<DeviceInfo[]>([]);
  let saving = $state(false);

  const dirty = $derived(!!draft && JSON.stringify(draft) !== JSON.stringify(saved));
  const liveSlots = $derived(new Set(devices.filter((d) => d.source === "airplay").map((d) => d.id)));

  onMount(() => {
    let unlisten: (() => void) | undefined;
    (async () => {
      const s = await getSettings();
      saved = s;
      draft = structuredClone(s);
      [statuses, devices] = await Promise.all([getSlotStatus(), getDevices()]);
      unlisten = await onDevicesChanged((d) => (devices = d));
    })();
    // receivers start in the background right after launch; refresh once they report
    const t = setTimeout(async () => (statuses = await getSlotStatus()), 1500);
    return () => {
      clearTimeout(t);
      unlisten?.();
    };
  });

  async function addSlot() {
    if (!draft || draft.airplaySlots.length >= MAX_SLOTS) return;
    const n = draft.airplaySlots.length + 1;
    const base = draft.airplaySlots[0]?.name.replace(/ \d+$/, "") ?? "Mirror";
    draft.airplaySlots = [...draft.airplaySlots, { name: `${base} ${n}`, enabled: true, mac: await newMac() }];
  }

  function removeSlot(i: number) {
    if (!draft) return;
    draft.airplaySlots = draft.airplaySlots.filter((_, j) => j !== i);
  }

  async function apply() {
    if (!draft) return;
    saving = true;
    try {
      statuses = await saveSettings($state.snapshot(draft));
      saved = await getSettings();
      draft = structuredClone(saved);
      const failed = statuses.find((s) => s.state === "error");
      if (failed && failed.state === "error") toast.error(failed.message);
      else toast.success("Receivers restarted");
    } catch (e) {
      toast.error(String(e));
    } finally {
      saving = false;
    }
  }

  function slotTone(i: number): "live" | "ready" | "error" | "off" {
    const st = statuses[i];
    if (liveSlots.has(`airplay-${i}`)) return "live";
    if (!st || st.state === "stopped") return "off";
    return st.state === "running" ? "ready" : "error";
  }
</script>

<Toaster position="bottom-right" />

<div class="grid h-screen grid-cols-[minmax(320px,380px)_1fr] bg-background text-foreground">
  <!-- receivers column -->
  <aside class="flex min-h-0 flex-col border-r border-border bg-card/40">
    <header class="px-6 pt-6 pb-5">
      <p class="font-mono text-[11px] tracking-[0.18em] text-muted-foreground uppercase">Mirroring</p>
      <h1 class="mt-1 text-xl font-semibold tracking-tight">Screen Phone</h1>
    </header>

    {#if draft}
      <section class="min-h-0 flex-1 overflow-y-auto px-4 pb-4">
        <div class="flex items-baseline justify-between px-2 pb-2">
          <h2 class="text-[13px] font-medium">AirPlay receivers</h2>
          <span class="font-mono text-[11px] text-muted-foreground">{draft.airplaySlots.length}/{MAX_SLOTS}</span>
        </div>

        <ul class="space-y-1.5">
          {#each draft.airplaySlots as slot, i (slot.mac)}
            {@const tone = slotTone(i)}
            {@const st = statuses[i]}
            <li class="slot group rounded-lg border border-border bg-background/60 px-3 py-2.5" data-tone={tone}>
              <div class="flex items-center gap-2.5">
                <span class="dot" aria-hidden="true"></span>
                <Input
                  bind:value={slot.name}
                  aria-label="Receiver name"
                  class="h-8 border-transparent bg-transparent px-1.5 text-sm shadow-none focus-visible:border-input"
                />
                <Switch bind:checked={slot.enabled} aria-label="Enable receiver" />
                {#if draft.airplaySlots.length > 1}
                  <Button variant="ghost" size="icon" class="size-7 text-muted-foreground" aria-label="Remove receiver" onclick={() => removeSlot(i)}>
                    <XIcon />
                  </Button>
                {/if}
              </div>
              <p class="mt-1 truncate pl-[18px] font-mono text-[11px] text-muted-foreground">
                {#if tone === "live"}streaming
                {:else if st?.state === "running"}ready · port {st.port}
                {:else if st?.state === "error"}<span class="text-destructive">{st.message}</span>
                {:else}off{/if}
              </p>
            </li>
          {/each}
        </ul>

        {#if draft.airplaySlots.length < MAX_SLOTS}
          <Button variant="ghost" class="mt-2 w-full justify-start text-muted-foreground" onclick={addSlot}>
            <PlusIcon /> Add receiver
          </Button>
        {/if}

        <AndroidPanel {devices} />

        <div class="mt-6 px-2">
          <h2 class="text-[13px] font-medium">Stream quality</h2>
          <p class="mt-0.5 text-xs text-muted-foreground">Max size requested from phones; they may send less.</p>
          <div class="mt-3 flex gap-1 rounded-lg bg-muted p-1" role="radiogroup" aria-label="Resolution">
            {#each PRESETS as p}
              {@const on = draft.width === p.w && draft.height === p.h}
              <button
                role="radio"
                aria-checked={on}
                class="seg flex-1 rounded-md py-1.5 text-xs font-medium"
                data-on={on}
                onclick={() => draft && ((draft.width = p.w), (draft.height = p.h))}>{p.label}</button>
            {/each}
          </div>
          <div class="mt-2 flex gap-1 rounded-lg bg-muted p-1" role="radiogroup" aria-label="Frame rate">
            {#each [30, 60] as f}
              <button role="radio" aria-checked={draft.fps === f} class="seg flex-1 rounded-md py-1.5 text-xs font-medium" data-on={draft.fps === f} onclick={() => draft && (draft.fps = f)}>{f} fps</button>
            {/each}
          </div>
          <h3 class="mt-4 text-xs text-muted-foreground">Android bitrate</h3>
          <div class="mt-1.5 flex gap-1 rounded-lg bg-muted p-1" role="radiogroup" aria-label="Android bitrate">
            {#each [4, 8, 16, 24] as mbps}
              <button role="radio" aria-checked={draft.androidBitrateMbps === mbps} class="seg flex-1 rounded-md py-1.5 text-xs font-medium" data-on={draft.androidBitrateMbps === mbps} onclick={() => draft && (draft.androidBitrateMbps = mbps)}>{mbps} Mbps</button>
            {/each}
          </div>

          <h3 class="mt-4 text-xs text-muted-foreground">Video decoding</h3>
          <div class="mt-1.5 flex gap-1 rounded-lg bg-muted p-1" role="radiogroup" aria-label="Video decoding">
            {#each DECODERS as d}
              <button role="radio" aria-checked={draft.decoder === d.value} title={d.hint} class="seg flex-1 rounded-md py-1.5 text-xs font-medium" data-on={draft.decoder === d.value} onclick={() => draft && (draft.decoder = d.value)}>{d.label}</button>
            {/each}
          </div>
          <p class="mt-1 text-[11px] text-muted-foreground">{DECODERS.find((d) => d.value === draft?.decoder)?.hint}</p>

          <label class="mt-4 flex items-center justify-between gap-3 text-sm">
            <span>Open a viewer when a device connects</span>
            <Switch bind:checked={draft.autoOpenViewer} />
          </label>
        </div>
      </section>

      <footer class="apply border-t border-border px-4 py-3" data-dirty={dirty}>
        <Button class="w-full" disabled={!dirty || saving} onclick={apply}>
          {saving ? "Restarting…" : "Apply changes"}
        </Button>
      </footer>
    {/if}
  </aside>

  <!-- devices -->
  <main class="flex min-h-0 flex-col">
    <header class="flex items-end justify-between px-8 pt-6 pb-4">
      <div>
        <h2 class="text-lg font-semibold tracking-tight">Connected</h2>
        <p class="text-sm text-muted-foreground">
          {devices.length === 0 ? "Waiting for a phone…" : `${devices.length} device${devices.length > 1 ? "s" : ""} mirroring`}
        </p>
      </div>
    </header>

    <div class="flex min-h-0 flex-1 flex-col overflow-y-auto px-8 pb-8">
      <SystemCheck />
      {#if devices.length === 0}
        <div class="empty grid flex-1 place-items-center py-10">
          <div class="max-w-sm text-center">
            <SmartphoneIcon class="mx-auto size-8 text-muted-foreground" />
            <p class="mt-4 text-sm font-medium">Mirror an iPhone or iPad</p>
            <p class="mt-1 text-sm text-balance text-muted-foreground">
              Open Control Center → Screen Mirroring and pick
              <span class="text-foreground">{draft?.airplaySlots.find((s) => s.enabled)?.name ?? "a receiver"}</span>.
              Both devices must be on the same network.
            </p>
          </div>
        </div>
      {:else}
        <div class="mt-4 grid grid-cols-[repeat(auto-fill,minmax(220px,1fr))] gap-3">
          {#each devices as d (d.id)}
            <article class="tile rounded-xl border border-border bg-card p-4">
              <div class="flex items-center gap-2">
                <span class="live-pill font-mono text-[10px] tracking-wider uppercase">Live</span>
                <span class="font-mono text-[11px] text-muted-foreground uppercase">{d.source}</span>
              </div>
              <h3 class="mt-3 truncate text-base font-semibold">{d.name}</h3>
              <p class="truncate text-xs text-muted-foreground">{d.model || d.receiver}</p>
              <p class="mt-3 font-mono text-[11px] text-muted-foreground">
                {d.width && d.height ? `${d.width}×${d.height}` : "negotiating…"} · {d.receiver}
              </p>
              <Button variant="secondary" size="sm" class="mt-4 w-full" onclick={() => openViewer(d.id)}>
                <MonitorUpIcon /> Open viewer
              </Button>
            </article>
          {/each}
        </div>
      {/if}
    </div>

    <p class="border-t border-border px-8 py-2.5 text-xs text-muted-foreground">
      OBS: add <span class="text-foreground">Window Capture</span> → pick “Mirror - …” → Capture Method
      <span class="text-foreground">Windows 10 (1903 and up)</span>.
    </p>
  </main>
</div>

<style>
  .seg {
    color: var(--muted-foreground);
    transition:
      background-color 150ms ease,
      color 150ms ease,
      transform 120ms var(--ease-out);
  }
  .seg[data-on="true"] {
    background: var(--background);
    color: var(--foreground);
    box-shadow: 0 1px 2px rgb(0 0 0 / 0.3);
  }
  .seg:active {
    transform: scale(0.97);
  }

  .live-pill {
    color: var(--live);
    background: color-mix(in oklch, var(--live) 14%, transparent);
    padding: 2px 6px;
    border-radius: 4px;
  }

  .tile {
    transition:
      opacity 250ms var(--ease-out),
      transform 250ms var(--ease-out);
    @starting-style {
      opacity: 0;
      transform: translateY(6px) scale(0.98);
    }
  }

  .apply {
    transition: opacity 200ms ease;
  }
  .apply[data-dirty="false"] {
    opacity: 0.6;
  }

  @media (prefers-reduced-motion: reduce) {
    .tile {
      transition: opacity 200ms ease;
      @starting-style {
        opacity: 0;
        transform: none;
      }
    }
  }
</style>
