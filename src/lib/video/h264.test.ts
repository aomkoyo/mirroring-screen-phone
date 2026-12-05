import { describe, expect, it } from "vitest";
import { codecFromSps, findSps, nalUnits, parsePacket } from "./h264";

const sps = [0x67, 0x64, 0x00, 0x28, 0xac];
const annexB = new Uint8Array([0, 0, 0, 1, ...sps, 0, 0, 1, 0x68, 0xee, 0, 0, 0, 1, 0x65, 0x88]);

describe("nalUnits", () => {
  it("splits 3- and 4-byte start codes without trailing zeros", () => {
    const units = [...nalUnits(annexB)].map((u) => [...u]);
    expect(units).toEqual([sps, [0x68, 0xee], [0x65, 0x88]]);
  });

  it("handles empty input", () => {
    expect([...nalUnits(new Uint8Array())]).toEqual([]);
  });
});

describe("codec string", () => {
  it("builds avc1 string from SPS profile/constraints/level", () => {
    const found = findSps(annexB);
    expect(found).not.toBeNull();
    expect(codecFromSps(found!)).toBe("avc1.640028");
  });

  it("returns null without SPS", () => {
    expect(findSps(new Uint8Array([0, 0, 1, 0x41, 0x9a]))).toBeNull();
  });
});

describe("parsePacket", () => {
  it("reads header fields", () => {
    const buf = new ArrayBuffer(20);
    const v = new DataView(buf);
    v.setUint8(0, 0);
    v.setBigUint64(1, 123456n, true);
    v.setUint8(9, 1);
    v.setBigUint64(10, 7_500n, true);
    v.setUint8(18, 0xaa);
    v.setUint8(19, 0xbb);
    const p = parsePacket(buf)!;
    expect(p.timestampUs).toBe(123456);
    expect(p.key).toBe(true);
    expect(p.sentMs).toBe(7.5);
    expect([...p.data]).toEqual([0xaa, 0xbb]);
  });

  it("rejects short or unknown packets", () => {
    expect(parsePacket(new ArrayBuffer(4))).toBeNull();
    const buf = new ArrayBuffer(19);
    new DataView(buf).setUint8(0, 9);
    expect(parsePacket(buf)).toBeNull();
  });
});
