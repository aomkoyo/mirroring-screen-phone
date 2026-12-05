// WebCodecs H.264 player: Annex-B packets in, frames painted onto a canvas.
import { codecFromSps, findSps, parsePacket } from "./h264";
import { LatencyMeter, type LatencyReport } from "./latency";
import { create2d, createGl, type Renderer } from "./renderer";

/** "auto" = GPU first, CPU after repeated GPU failures; "cpu" for machines without a usable GPU. */
export type DecoderMode = "auto" | "gpu" | "cpu";

export interface PlayerStats {
  width: number;
  height: number;
  fps: number;
  /** packets received per second (before decoding) */
  pps: number;
  codec: string;
  /** decoder actually in use */
  hardware: boolean;
  lastError: string;
  waiting: boolean;
  latency: LatencyReport | null;
}

const ACCEL: Record<DecoderMode, HardwareAcceleration> = {
  auto: "prefer-hardware",
  gpu: "prefer-hardware",
  cpu: "prefer-software",
};
const FALLBACK_AFTER_ERRORS = 3;

export class H264Player {
  private decoder: VideoDecoder | null = null;
  private codec = "";
  private waitingForKey = true;
  private frames = 0;
  private packets = 0;
  private lastError = "";
  private errors = 0;
  private accel: HardwareAcceleration;
  private lastStatAt = performance.now();
  private meter = new LatencyMeter();
  private renderer: Renderer | null = null;
  private rendererKind: "2d" | "gl" | null = null;
  private sharpness = 0;

  constructor(
    /** two canvases because a canvas can only ever hold one context type */
    private canvases: { flat: HTMLCanvasElement; gl: HTMLCanvasElement },
    private onStats: (s: PlayerStats) => void,
    /** called after a decode failure; the owner should resubscribe to get a fresh GOP */
    private onFatal: () => void = () => {},
    private mode: DecoderMode = "auto",
  ) {
    this.accel = ACCEL[mode];
  }

  static supported(): boolean {
    return typeof VideoDecoder !== "undefined";
  }

  /** 0 = off, ~0.5 subtle, 1.5 strong. Switches between the 2D and WebGL paths. */
  setSharpness(amount: number): void {
    this.sharpness = Math.max(0, Math.min(2, amount));
  }

  setMode(mode: DecoderMode): void {
    if (mode === this.mode) return;
    this.mode = mode;
    this.accel = ACCEL[mode];
    this.errors = 0;
    if (!this.decoder) return; // not started yet: the first keyframe uses the new preference
    // mid-stream: rebuild from a fresh GOP replay with the new preference
    this.decoder.close();
    this.decoder = null;
    this.waitingForKey = true;
    this.onFatal();
  }

  /** Which canvas is showing, so the owner can hide the other one. */
  get activeCanvas(): "flat" | "gl" {
    return this.rendererKind === "gl" ? "gl" : "flat";
  }

  push(buf: ArrayBuffer): void {
    const pkt = parsePacket(buf);
    if (!pkt) return;
    this.packets++;
    this.meter.received(pkt.timestampUs, pkt.sentMs);
    this.tickStats();
    if (pkt.key) {
      const sps = findSps(pkt.data);
      // new SPS = new stream config (rotation / resolution change): rebuild decoder
      if (sps) this.ensureDecoder(codecFromSps(sps));
      this.waitingForKey = false;
    }
    if (this.waitingForKey || !this.decoder || this.decoder.state !== "configured") return;
    // never drop delta frames: every later frame references them (dropping = corruption)
    try {
      this.decoder.decode(
        new EncodedVideoChunk({ type: pkt.key ? "key" : "delta", timestamp: pkt.timestampUs, data: pkt.data }),
      );
    } catch (e) {
      this.fail(e instanceof Error ? e.message : String(e));
    }
  }

  private fail(message: string): void {
    this.lastError = message;
    console.warn("VideoDecoder error", message);
    if (++this.errors >= FALLBACK_AFTER_ERRORS && this.mode === "auto" && this.accel !== "prefer-software") {
      this.accel = "prefer-software";
    }
    this.decoder = null;
    this.waitingForKey = true;
    this.onFatal();
  }

  private ensureDecoder(codec: string): void {
    if (this.decoder && this.decoder.state === "configured" && codec === this.codec) return;
    this.decoder?.close();
    this.codec = codec;
    this.decoder = new VideoDecoder({
      output: (frame) => this.paint(frame),
      error: (e) => this.fail(e.message),
    });
    this.decoder.configure({ codec, optimizeForLatency: true, hardwareAcceleration: this.accel });
  }

  private paint(frame: VideoFrame): void {
    this.errors = 0; // fall back to CPU only after consecutive failures, not one bad replay
    this.meter.decoded(frame.timestamp);
    // hidden viewer: keep decoding (references must stay intact) but skip the draw
    if (!document.hidden) {
      this.ensureRenderer()?.draw(frame, this.sharpness);
      this.meter.painted(frame.timestamp);
    }
    frame.close();
    this.frames++;
  }

  private ensureRenderer(): Renderer | null {
    const want = this.sharpness > 0 ? "gl" : "2d";
    if (this.rendererKind === want) return this.renderer;
    // WebGL unavailable (no GPU, blocklisted driver): stay on 2D without sharpening
    const next = want === "gl" ? createGl(this.canvases.gl) : create2d(this.canvases.flat);
    if (!next) return this.renderer ?? (this.renderer = create2d(this.canvases.flat));
    this.renderer?.dispose();
    this.renderer = next;
    this.rendererKind = want;
    return next;
  }

  private tickStats(): void {
    const now = performance.now();
    const dt = now - this.lastStatAt;
    if (dt < 1000) return;
    const c = this.activeCanvas === "gl" ? this.canvases.gl : this.canvases.flat;
    this.onStats({
      width: c.width,
      height: c.height,
      fps: Math.round((this.frames * 1000) / dt),
      pps: Math.round((this.packets * 1000) / dt),
      codec: this.codec,
      hardware: this.accel !== "prefer-software",
      lastError: this.lastError,
      waiting: this.waitingForKey,
      latency: this.meter.report(),
    });
    this.frames = 0;
    this.packets = 0;
    this.lastStatAt = now;
  }

  reset(): void {
    this.waitingForKey = true;
  }

  close(): void {
    this.decoder?.close();
    this.decoder = null;
    this.renderer?.dispose();
  }
}
