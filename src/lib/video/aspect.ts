// Viewer window aspect-ratio lock: keeps the window's client area at a fixed ratio
// (e.g. 16:9 for a fixed OBS canvas, or the phone's own ratio for no black bars).

export type AspectMode = "free" | "device" | "16:9" | "9:16";
export const ASPECT_MODES: AspectMode[] = ["free", "device", "16:9", "9:16"];
export const ASPECT_LABEL: Record<AspectMode, string> = {
  free: "Free",
  device: "Fit phone",
  "16:9": "16:9",
  "9:16": "9:16",
};

/** width / height, or null when the window may take any shape. */
export function aspectRatio(mode: AspectMode, video?: { width: number; height: number }): number | null {
  if (mode === "free") return null;
  if (mode === "device") return video && video.width > 0 && video.height > 0 ? video.width / video.height : null;
  const [w, h] = mode.split(":").map(Number);
  return w / h;
}

export interface Size {
  width: number;
  height: number;
}

/** Ignore differences this small (rounding, DPI) so the window does not jitter. */
const SLACK_PX = 2;

/**
 * Size the window should snap to after the user resized it from `prev` to `cur`.
 * The dimension the user changed more is kept; the other follows the ratio.
 * Returns null when `cur` already matches.
 */
export function snapResize(prev: Size, cur: Size, ratio: number): Size | null {
  const keepWidth = Math.abs(cur.width - prev.width) >= Math.abs(cur.height - prev.height);
  const next = keepWidth
    ? { width: cur.width, height: Math.round(cur.width / ratio) }
    : { width: Math.round(cur.height * ratio), height: cur.height };
  return Math.abs(next.width - cur.width) <= SLACK_PX && Math.abs(next.height - cur.height) <= SLACK_PX ? null : next;
}

/** Reshape to `ratio` keeping roughly the same area, shrunk to fit inside `max`. */
export function reshape(cur: Size, ratio: number, max?: Size): Size {
  const area = cur.width * cur.height;
  let width = Math.sqrt(area * ratio);
  let height = width / ratio;
  if (max) {
    const scale = Math.min(1, max.width / width, max.height / height);
    width *= scale;
    height *= scale;
  }
  return { width: Math.round(width), height: Math.round(height) };
}
