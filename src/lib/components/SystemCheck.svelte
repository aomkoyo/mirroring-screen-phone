<script lang="ts">
  import { onMount } from "svelte";
  import { toast } from "svelte-sonner";
  import { openUrl } from "@tauri-apps/plugin-opener";
  import RefreshIcon from "@lucide/svelte/icons/refresh-cw";
  import { Button } from "$lib/components/ui/button/index.js";
  import { systemCheck, systemFix, type Check } from "$lib/api";

  const BONJOUR_URL = "https://support.apple.com/kb/DL999";

  let checks = $state<Check[]>([]);
  let loading = $state(true);
  let fixing = $state<string | null>(null);
  let open = $state(false);

  const problems = $derived(checks.filter((c) => c.status !== "ok"));

  /** H.264 decode support in this WebView (the viewers use the same engine). */
  async function decoderCheck(): Promise<Check> {
    const base: Omit<Check, "status" | "detail"> = { id: "decoder", label: "Video decoder", fix: null };
    if (typeof VideoDecoder === "undefined") {
      return { ...base, status: "missing", detail: "WebView2 has no WebCodecs: update Microsoft Edge WebView2" };
    }
    const probe = async (hardwareAcceleration: HardwareAcceleration) =>
      (await VideoDecoder.isConfigSupported({ codec: "avc1.640033", hardwareAcceleration }).catch(() => null))?.supported;
    if (await probe("prefer-hardware")) return { ...base, status: "ok", detail: "GPU H.264 decoding available" };
    if (await probe("prefer-software")) return { ...base, status: "warn", detail: "No GPU decoder: using CPU (set Video decoding to CPU)" };
    return { ...base, status: "missing", detail: "H.264 decoding is not supported on this PC" };
  }

  async function run() {
    loading = true;
    try {
      const [sys, dec] = await Promise.all([systemCheck(), decoderCheck()]);
      checks = [...sys, dec];
      if (problems.some((c) => c.status === "missing")) open = true;
    } catch (e) {
      toast.error(String(e));
    } finally {
      loading = false;
    }
  }

  async function fix(c: Check) {
    if (c.id === "bonjour" && c.fix === "Download") {
      await openUrl(BONJOUR_URL);
      return;
    }
    fixing = c.id;
    try {
      if (c.id === "wireless-display") toast.info("Installing Wireless Display, this can take a few minutes…");
      await systemFix(c.id);
      toast.success(`${c.label}: fixed`);
      await run();
    } catch (e) {
      toast.error(`${c.label}: ${e}`);
    } finally {
      fixing = null;
    }
  }

  onMount(run);
</script>

<section class="check rounded-xl border border-border bg-card" aria-labelledby="syscheck-title">
  <button class="flex w-full items-center gap-2.5 px-4 py-3 text-left" aria-expanded={open} onclick={() => (open = !open)}>
    <span class="dot" data-status={loading ? "" : problems.some((c) => c.status === "missing") ? "missing" : problems.length ? "warn" : "ok"} aria-hidden="true"></span>
    <span id="syscheck-title" class="text-sm font-medium">System check</span>
    <span class="text-xs text-muted-foreground">
      {#if loading}checking…{:else if problems.length === 0}all good{:else}{problems.length} to fix{/if}
    </span>
    <span class="ml-auto font-mono text-[11px] text-muted-foreground">{open ? "hide" : "show"}</span>
  </button>

  {#if open}
    <ul class="border-t border-border px-2 py-2">
      {#each checks as c (c.id)}
        <li class="flex items-center gap-3 rounded-lg px-2 py-2">
          <span class="dot" data-status={c.status} aria-hidden="true"></span>
          <div class="min-w-0 flex-1">
            <p class="text-sm">{c.label}</p>
            <p class="text-xs text-muted-foreground">{c.detail}</p>
          </div>
          {#if c.fix}
            <Button size="sm" variant={c.status === "missing" ? "default" : "secondary"} disabled={fixing !== null} onclick={() => fix(c)}>
              {fixing === c.id ? "Working…" : c.fix}
            </Button>
          {/if}
        </li>
      {/each}
    </ul>
    <div class="flex items-center justify-between border-t border-border px-4 py-2">
      <p class="text-[11px] text-muted-foreground">Fixes that change Windows settings ask for admin approval.</p>
      <Button variant="ghost" size="sm" disabled={loading} onclick={run}><RefreshIcon /> Re-check</Button>
    </div>
  {/if}
</section>

<style>
  /* shape from the shared .dot (app.css); colour = check result */
  .dot[data-status="ok"] {
    background: oklch(0.72 0.17 150);
    opacity: 1;
  }
  .dot[data-status="warn"] {
    background: oklch(0.8 0.15 80);
    opacity: 1;
  }
  .dot[data-status="missing"] {
    background: var(--destructive);
    opacity: 1;
  }
</style>
