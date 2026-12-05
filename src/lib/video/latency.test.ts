import { describe, expect, it } from "vitest";
import { LatencyMeter } from "./latency";

describe("LatencyMeter", () => {
  it("splits total latency into hops", () => {
    let t = 1000;
    const m = new LatencyMeter(() => t);
    m.received(1, 990); // handed off 990, received 1000
    t = 1008;
    m.decoded(1);
    t = 1010;
    m.painted(1);
    const r = m.report()!;
    expect(r.ipc.avg).toBe(10);
    expect(r.decode.avg).toBe(8);
    expect(r.paint.avg).toBe(2);
    expect(r.total.avg).toBe(20);
    expect(m.report()).toBeNull(); // window resets
  });

  it("ignores GOP replay packets", () => {
    const m = new LatencyMeter(() => 10_000);
    m.received(1, 1_000);
    m.decoded(1);
    m.painted(1);
    expect(m.report()).toBeNull();
  });
});
