// WebCodecs H.264 player: Annex-B packets in, frames painted onto a canvas.
import { codecFromSps, findSps, parsePacket } from "./h264";

export interface PlayerStats {
  width: number;
  height: number;
  fps: number;
  codec: string;
}

export class H264Player {
  private decoder: VideoDecoder | null = null;
  private codec = "";
  private waitingForKey = true;
  private frames = 0;
  private lastStatAt = performance.now();
  private ctx: CanvasRenderingContext2D;

  constructor(
    private canvas: HTMLCanvasElement,
    private onStats: (s: PlayerStats) => void,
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
    if (pkt.key) {
      const sps = findSps(pkt.data);
      // new SPS = new stream config (rotation / resolution change): rebuild decoder
      if (sps) this.ensureDecoder(codecFromSps(sps));
      this.waitingForKey = false;
    }
    if (this.waitingForKey || !this.decoder || this.decoder.state !== "configured") return;
    // drop instead of queueing when the decoder falls behind: latency beats completeness
    if (this.decoder.decodeQueueSize > 4 && !pkt.key) return;
    try {
      this.decoder.decode(
        new EncodedVideoChunk({ type: pkt.key ? "key" : "delta", timestamp: pkt.timestampUs, data: pkt.data }),
      );
    } catch {
      this.waitingForKey = true;
    }
  }

  private ensureDecoder(codec: string): void {
    if (this.decoder && this.decoder.state === "configured" && codec === this.codec) return;
    this.decoder?.close();
    this.codec = codec;
    this.decoder = new VideoDecoder({
      output: (frame) => this.paint(frame),
      error: () => {
        // decoder dies on corrupt input; recover on the next keyframe
        this.waitingForKey = true;
        this.decoder = null;
      },
    });
    this.decoder.configure({ codec, optimizeForLatency: true, hardwareAcceleration: "prefer-hardware" });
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
    const now = performance.now();
    if (now - this.lastStatAt >= 1000) {
      this.onStats({ width: w, height: h, fps: Math.round((this.frames * 1000) / (now - this.lastStatAt)), codec: this.codec });
      this.frames = 0;
      this.lastStatAt = now;
    }
  }

  reset(): void {
    this.waitingForKey = true;
  }

  close(): void {
    this.decoder?.close();
    this.decoder = null;
  }
}
