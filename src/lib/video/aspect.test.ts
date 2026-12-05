import { describe, expect, it } from "vitest";
import { aspectRatio, reshape, snapResize } from "./aspect";

describe("aspect lock", () => {
  it("parses fixed ratios and follows the video in device mode", () => {
    expect(aspectRatio("16:9")).toBeCloseTo(16 / 9);
    expect(aspectRatio("9:16")).toBeCloseTo(9 / 16);
    expect(aspectRatio("free")).toBeNull();
    expect(aspectRatio("device", { width: 1920, height: 886 })).toBeCloseTo(1920 / 886);
    expect(aspectRatio("device")).toBeNull();
  });

  it("keeps the dimension the user dragged", () => {
    const prev = { width: 1600, height: 900 };
    expect(snapResize(prev, { width: 1280, height: 900 }, 16 / 9)).toEqual({ width: 1280, height: 720 });
    expect(snapResize(prev, { width: 1600, height: 450 }, 16 / 9)).toEqual({ width: 800, height: 450 });
  });

  it("leaves an already-matching size alone", () => {
    expect(snapResize({ width: 1, height: 1 }, { width: 1280, height: 721 }, 16 / 9)).toBeNull();
  });

  it("reshapes keeping area and fits the screen", () => {
    expect(reshape({ width: 900, height: 900 }, 16 / 9)).toEqual({ width: 1200, height: 675 });
    expect(reshape({ width: 900, height: 900 }, 9 / 16, { width: 1920, height: 1000 })).toEqual({ width: 563, height: 1000 });
  });
});
