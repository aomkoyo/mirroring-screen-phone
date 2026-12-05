// Per-hop video latency inside this app, on the shared wall clock (unix ms):
//   ipc     = backend got the frame -> viewer JS received it
//   decode  = received              -> decoder output
//   paint   = decoder output        -> drawn on the canvas
//   total   = backend               -> drawn
// Phone-side capture/encode/Wi-Fi time is not measurable here (no shared clock).

/** Packets this late at arrival are a GOP replay for a new viewer, not live latency. */
const REPLAY_THRESHOLD_MS = 300;
const MAX_PENDING = 240;

export interface Hop {
  avg: number;
  max: number;
}

export interface LatencyReport {
  ipc: Hop;
  decode: Hop;
  paint: Hop;
  total: Hop;
  samples: number;
}

interface Pending {
  sent: number;
  recv: number;
  out: number;
}

class Acc {
  sum = 0;
  max = 0;
  n = 0;
  add(v: number) {
    this.sum += v;
    this.max = Math.max(this.max, v);
    this.n++;
  }
  hop(): Hop {
    return { avg: this.n ? this.sum / this.n : 0, max: this.max };
  }
}

export const nowMs = (): number => performance.timeOrigin + performance.now();

export class LatencyMeter {
  private pending = new Map<number, Pending>();
  private acc = { ipc: new Acc(), decode: new Acc(), paint: new Acc(), total: new Acc() };

  constructor(private clock: () => number = nowMs) {}

  received(ts: number, sentMs: number): void {
    const recv = this.clock();
    if (recv - sentMs > REPLAY_THRESHOLD_MS) return;
    if (this.pending.size >= MAX_PENDING) this.pending.clear(); // decoder stalled; start over
    this.pending.set(ts, { sent: sentMs, recv, out: 0 });
  }

  decoded(ts: number): void {
    const p = this.pending.get(ts);
    if (p) p.out = this.clock();
  }

  painted(ts: number): void {
    const p = this.pending.get(ts);
    if (!p || !p.out) return;
    this.pending.delete(ts);
    const done = this.clock();
    this.acc.ipc.add(p.recv - p.sent);
    this.acc.decode.add(p.out - p.recv);
    this.acc.paint.add(done - p.out);
    this.acc.total.add(done - p.sent);
  }

  /** Summary since the previous call; null when nothing was painted. */
  report(): LatencyReport | null {
    const a = this.acc;
    if (!a.total.n) return null;
    const r = {
      ipc: a.ipc.hop(),
      decode: a.decode.hop(),
      paint: a.paint.hop(),
      total: a.total.hop(),
      samples: a.total.n,
    };
    this.acc = { ipc: new Acc(), decode: new Acc(), paint: new Acc(), total: new Acc() };
    return r;
  }
}

export function formatReport(r: LatencyReport): string {
  const f = (h: Hop) => `${h.avg.toFixed(1)}/${h.max.toFixed(0)}`;
  return `avg/max ms - ipc ${f(r.ipc)} | decode ${f(r.decode)} | paint ${f(r.paint)} | total ${f(r.total)} (${r.samples} frames)`;
}
