import { setTimeout as delay } from "node:timers/promises";

export type Frame = { width: number; height: number; pixels: Buffer };

export type SettleOptions = {
  // Wait this long before the first grab, for an animation that starts late.
  min?: number;
  // The screen before the action: wait up to `change` ms for it to differ before looking for stability.
  from?: Frame;
  change?: number;
  // Lets an action that may legitimately leave the screen as it was settle anyway instead of failing.
  still?: boolean;
  // Settled early once the screen matches this frame (the bare desktop after a reset).
  target?: Frame;
  // Consecutive grabs that must match.
  frames?: number;
  interval?: number;
  // Pixels allowed to differ between grabs that still count as a match, and how far (out of 255) a channel may move
  // before its pixel counts as changed: glass shaders shimmer by a few levels forever.
  tolerance?: number;
  channel?: number;
  timeout?: number;
  signal?: AbortSignal;
};

export type Settled = { frame: Frame; elapsed: number; grabs: number; changed: boolean; matchedTarget: boolean };

export function parsePpm(data: Buffer): Frame {
  let offset = 0;
  const fields: string[] = [];
  while (fields.length < 4) {
    while (offset < data.length && /\s/.test(String.fromCharCode(data[offset]))) offset++;
    if (data[offset] === 0x23) {
      while (offset < data.length && data[offset] !== 0x0a) offset++;
      continue;
    }
    const start = offset;
    while (offset < data.length && !/\s/.test(String.fromCharCode(data[offset]))) offset++;
    if (start === offset) throw new Error("truncated PPM header");
    fields.push(data.subarray(start, offset).toString("latin1"));
  }
  const [magic, w, h, max] = fields;
  if (magic !== "P6" || max !== "255") throw new Error(`unsupported PPM (${magic}, max ${max})`);
  const width = Number(w);
  const height = Number(h);
  const pixels = data.subarray(offset + 1, offset + 1 + width * height * 3);
  if (pixels.length !== width * height * 3) throw new Error("truncated PPM data");
  return { width, height, pixels };
}

export function crop(frame: Frame, box: { x: number; y: number; w: number; h: number }): Frame {
  const rows: Buffer[] = [];
  for (let y = box.y; y < box.y + box.h; y++) rows.push(frame.pixels.subarray((y * frame.width + box.x) * 3, (y * frame.width + box.x + box.w) * 3));
  return { width: box.w, height: box.h, pixels: Buffer.concat(rows) };
}

// Pixels whose channels differ by more than `channel` (out of 255); dithering and noise stay under it.
export function difference(a: Frame, b: Frame, channel = 2): number {
  if (a.width !== b.width || a.height !== b.height) return a.width * a.height;
  if (a.pixels.equals(b.pixels)) return 0;
  const p = a.pixels;
  const q = b.pixels;
  let count = 0;
  for (let i = 0; i < p.length; i += 3) {
    if (Math.abs(p[i] - q[i]) > channel || Math.abs(p[i + 1] - q[i + 1]) > channel || Math.abs(p[i + 2] - q[i + 2]) > channel) count++;
  }
  return count;
}

// Where two frames differ, for explaining a screen that will not settle.
export function changes(a: Frame, b: Frame, channel = 2) {
  let count = 0, peak = 0, x0 = a.width, y0 = a.height, x1 = -1, y1 = -1;
  if (a.width === b.width && a.height === b.height)
    for (let i = 0; i < a.pixels.length; i += 3) {
      const delta = Math.max(Math.abs(a.pixels[i] - b.pixels[i]), Math.abs(a.pixels[i + 1] - b.pixels[i + 1]), Math.abs(a.pixels[i + 2] - b.pixels[i + 2]));
      if (delta <= channel) continue;
      const x = (i / 3) % a.width, y = Math.floor(i / 3 / a.width);
      count++;
      peak = Math.max(peak, delta);
      x0 = Math.min(x0, x); y0 = Math.min(y0, y); x1 = Math.max(x1, x); y1 = Math.max(y1, y);
    }
  return { count, peak, box: count ? { x: x0, y: y0, w: x1 - x0 + 1, h: y1 - y0 + 1 } : undefined };
}

export class Unsettled extends Error {}

export async function settle(grab: () => Promise<Frame>, options: SettleOptions = {}): Promise<Settled> {
  const { min = 0, from, change = 2000, still = false, target, frames = 3, interval = 100, tolerance = 0, channel = 10, timeout = 15_000, signal } = options;
  const started = Date.now();
  const wait = (ms: number) => ms > 0 ? delay(ms, undefined, { signal }) : Promise.resolve();
  await wait(min);
  let grabs = 0;
  const next = async () => {
    signal?.throwIfAborted();
    grabs++;
    return grab();
  };
  let frame = await next();
  let changed = !from;
  if (from) {
    const until = Date.now() + change;
    while (!(changed = difference(frame, from, channel) > tolerance) && Date.now() < until) {
      await wait(interval);
      frame = await next();
    }
    if (!changed && !still) throw new Unsettled(`nothing changed on screen within ${change} ms of the action`);
  }
  // Every grab in a run is compared with the run's first, so a slow fade cannot pass as still a few levels at a time.
  let run = 1;
  let last = 0;
  let anchor = frame;
  let previous = frame;
  for (;;) {
    if (target && difference(frame, target, channel) <= tolerance)
      return { frame, elapsed: Date.now() - started, grabs, changed, matchedTarget: true };
    if (run >= frames) return { frame, elapsed: Date.now() - started, grabs, changed, matchedTarget: false };
    if (Date.now() - started > timeout) {
      const { peak, box } = changes(previous, frame, channel);
      throw new Unsettled(`the screen did not settle within ${timeout} ms (${last} pixels still changing between grabs` +
        (box ? `, by up to ${peak}/255 within ${box.w}x${box.h}+${box.x}+${box.y})` : ")"));
    }
    await wait(interval);
    const fresh = await next();
    last = difference(fresh, anchor, channel);
    if (last <= tolerance) run++;
    else {
      run = 1;
      anchor = fresh;
    }
    previous = frame;
    frame = fresh;
  }
}
