// WebCodecs H.264 player: Annex-B packets in, frames painted onto a canvas.
import { codecFromSps, findSps, parsePacket } from "./h264";

export interface PlayerStats {
  width: number;
  height: number;
  fps: number;
  /** packets received per second (before decoding) */
  pps: number;
  codec: string;
  lastError: string;
  waiting: boolean;
}

export class H264Player {
  private decoder: VideoDecoder | null = null;
  private codec = "";
  private waitingForKey = true;
  private frames = 0;
  private packets = 0;
  private lastError = "";
  private errors = 0;
  private accel: HardwareAcceleration = "prefer-hardware";
  private lastStatAt = performance.now();
  private ctx: CanvasRenderingContext2D;

  constructor(
    private canvas: HTMLCanvasElement,
    private onStats: (s: PlayerStats) => void,
    /** called after a decode failure; the owner should resubscribe to get a fresh GOP */
    private onFatal: () => void = () => {},
  ) {
    const ctx = canvas.getContext("2d", { alpha: false, desynchronized: true });
    if (!ctx) throw new Error("2D canvas unavailable");
    this.ctx = ctx;
  }

  static supported(): boolean {
    return typeof VideoDecoder !== "undefined";
  }

  push(buf: ArrayBuffer): void {
    const pkt = parsePacket(buf);
    if (!pkt) return;
    this.packets++;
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
      this.lastError = e instanceof Error ? e.message : String(e);
      this.waitingForKey = true;
      this.onFatal();
    }
  }

  private ensureDecoder(codec: string): void {
    if (this.decoder && this.decoder.state === "configured" && codec === this.codec) return;
    this.decoder?.close();
    this.codec = codec;
    this.decoder = new VideoDecoder({
      output: (frame) => this.paint(frame),
      error: (e) => {
        // decoder dies on corrupt input; recover on the next keyframe
        this.lastError = e.message;
        console.warn("VideoDecoder error", e);
        // some GPU decoders reject iOS streams: after repeated failures use software
        if (++this.errors >= 3 && this.accel === "prefer-hardware") this.accel = "prefer-software";
        this.waitingForKey = true;
        this.decoder = null;
        this.onFatal();
      },
    });
    this.decoder.configure({ codec, optimizeForLatency: true, hardwareAcceleration: this.accel });
  }

  private paint(frame: VideoFrame): void {
    const w = frame.displayWidth;
    const h = frame.displayHeight;
    if (this.canvas.width !== w || this.canvas.height !== h) {
      this.canvas.width = w;
      this.canvas.height = h;
    }
    this.ctx.drawImage(frame, 0, 0, w, h);
    frame.close();
    this.frames++;
  }

  private tickStats(): void {
    const now = performance.now();
    const dt = now - this.lastStatAt;
    if (dt < 1000) return;
    this.onStats({
      width: this.canvas.width,
      height: this.canvas.height,
      fps: Math.round((this.frames * 1000) / dt),
      pps: Math.round((this.packets * 1000) / dt),
      codec: `${this.codec}${this.accel === "prefer-software" ? " sw" : ""}`,
      lastError: this.lastError,
      waiting: this.waitingForKey,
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
  }
}
