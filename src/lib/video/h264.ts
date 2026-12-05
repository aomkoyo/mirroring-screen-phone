// Pure helpers for the Annex-B H.264 packets coming from the Rust hub.

export const HEADER_LEN = 18;
export const FLAG_KEY = 1;

export interface Packet {
  timestampUs: number;
  key: boolean;
  /** when the backend handed the packet to IPC, unix ms */
  sentMs: number;
  data: Uint8Array;
}

/** Wire format: [0] kind | [1..9] timestamp µs | [9] flags | [10..18] sent unix µs |
 *  payload, all little-endian (see stream.rs). */
export function parsePacket(buf: ArrayBuffer): Packet | null {
  if (buf.byteLength <= HEADER_LEN) return null;
  const view = new DataView(buf);
  if (view.getUint8(0) !== 0) return null;
  return {
    timestampUs: Number(view.getBigUint64(1, true)),
    key: (view.getUint8(9) & FLAG_KEY) !== 0,
    sentMs: Number(view.getBigUint64(10, true)) / 1000,
    data: new Uint8Array(buf, HEADER_LEN),
  };
}

/** Yields each NAL unit payload (without start code). */
export function* nalUnits(buf: Uint8Array): Generator<Uint8Array> {
  let start = -1;
  let i = 0;
  while (i + 3 <= buf.length) {
    if (buf[i] === 0 && buf[i + 1] === 0 && buf[i + 2] === 1) {
      if (start >= 0) {
        // trim the extra zero of a 4-byte start code
        let end = i;
        if (end > start && buf[end - 1] === 0) end--;
        yield buf.subarray(start, end);
      }
      i += 3;
      start = i;
    } else {
      i++;
    }
  }
  if (start >= 0 && start < buf.length) yield buf.subarray(start);
}

/** First SPS NAL (type 7) in the buffer, if any. */
export function findSps(buf: Uint8Array): Uint8Array | null {
  for (const nal of nalUnits(buf)) {
    if (nal.length >= 4 && (nal[0] & 0x1f) === 7) return nal;
  }
  return null;
}

const hex = (n: number) => n.toString(16).padStart(2, "0");

/** RFC 6381 codec string, e.g. "avc1.640028" (profile, constraints, level). */
export function codecFromSps(sps: Uint8Array): string {
  return `avc1.${hex(sps[1])}${hex(sps[2])}${hex(sps[3])}`;
}
