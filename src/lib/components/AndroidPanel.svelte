<script lang="ts">
  import { onMount } from "svelte";
  import { toast } from "svelte-sonner";
  import { Button } from "$lib/components/ui/button/index.js";
  import { Input } from "$lib/components/ui/input/index.js";
  import {
    adbConnect,
    androidDevices,
    androidSessions,
    androidStart,
    androidStop,
    onDeviceDisconnected,
    onDeviceError,
    type AndroidDevice,
    type DeviceInfo,
  } from "$lib/api";

  let { devices }: { devices: DeviceInfo[] } = $props();

  const POLL_MS = 3000;
  const SCRCPY_PREFIX = "scrcpy-";

  let phones = $state<AndroidDevice[]>([]);
  let active = $state<Set<string>>(new Set());
  let adbError = $state("");
  let address = $state("");
  let connecting = $state(false);

  const live = $derived(new Set(devices.filter((d) => d.source === "scrcpy").map((d) => d.id.slice(SCRCPY_PREFIX.length))));

  async function refresh() {
    try {
      phones = await androidDevices();
      adbError = "";
    } catch (e) {
      adbError = String(e);
    }
  }

  // the backend session ends on its own (unplugged, error): forget it here too
  function ended(serial: string) {
    if (!active.has(serial)) return;
    active = new Set([...active].filter((s) => s !== serial));
    void androidStop(serial);
  }

  onMount(() => {
    const unsubs: Array<() => void> = [];
    (async () => {
      active = new Set(await androidSessions());
      await refresh();
      unsubs.push(
        await onDeviceError(({ id, message }) => {
          if (!id.startsWith(SCRCPY_PREFIX)) return;
          toast.error(message);
          ended(id.slice(SCRCPY_PREFIX.length));
        }),
      );
      unsubs.push(await onDeviceDisconnected((id) => id.startsWith(SCRCPY_PREFIX) && ended(id.slice(SCRCPY_PREFIX.length))));
    })();
    const t = setInterval(refresh, POLL_MS);
    return () => {
      clearInterval(t);
      unsubs.forEach((u) => u());
    };
  });

  async function toggle(p: AndroidDevice) {
    if (active.has(p.serial)) {
      ended(p.serial);
      return;
    }
    active = new Set([...active, p.serial]);
    await androidStart(p.serial, p.model);
  }

  async function connect(e: SubmitEvent) {
    e.preventDefault();
    connecting = true;
    try {
      toast.success(await adbConnect(address.trim()));
      address = "";
      await refresh();
    } catch (err) {
      toast.error(String(err));
    } finally {
      connecting = false;
    }
  }

  function tone(p: AndroidDevice): "live" | "ready" | "error" | "off" {
    if (live.has(p.serial)) return "live";
    if (p.state !== "device") return "error";
    return active.has(p.serial) ? "ready" : "off";
  }

  function status(p: AndroidDevice): string {
    if (live.has(p.serial)) return "streaming";
    if (p.state === "unauthorized") return "allow USB debugging on the phone";
    if (p.state !== "device") return p.state;
    return active.has(p.serial) ? "starting…" : p.serial;
  }
</script>

<div class="mt-6">
  <div class="flex items-baseline justify-between px-2 pb-2">
    <h2 class="text-[13px] font-medium">Android (USB / Wi-Fi debugging)</h2>
    <span class="font-mono text-[11px] text-muted-foreground">{phones.length}</span>
  </div>

  {#if adbError}
    <p class="px-2 text-xs text-destructive">{adbError}</p>
  {:else if phones.length === 0}
    <p class="px-2 text-xs text-muted-foreground">Plug in a phone with USB debugging on, or connect over Wi-Fi below.</p>
  {/if}

  <ul class="space-y-1.5">
    {#each phones as p (p.serial)}
      {@const t = tone(p)}
      <li class="slot rounded-lg border border-border bg-background/60 px-3 py-2.5" data-tone={t}>
        <div class="flex items-center gap-2.5">
          <span class="dot" aria-hidden="true"></span>
          <span class="min-w-0 flex-1 truncate px-1.5 text-sm">{p.model}</span>
          <Button
            size="sm"
            variant={active.has(p.serial) ? "secondary" : "default"}
            disabled={p.state !== "device"}
            onclick={() => toggle(p)}>{active.has(p.serial) ? "Stop" : "Mirror"}</Button
          >
        </div>
        <p class="mt-1 truncate pl-[18px] font-mono text-[11px] text-muted-foreground">{status(p)}</p>
      </li>
    {/each}
  </ul>

  <form class="mt-2 flex gap-1.5 px-1" onsubmit={connect}>
    <Input bind:value={address} placeholder="192.168.1.20:5555" aria-label="Phone address for adb connect" class="h-8 font-mono text-xs" />
    <Button type="submit" size="sm" variant="secondary" disabled={!address.trim() || connecting}>Connect</Button>
  </form>
</div>
