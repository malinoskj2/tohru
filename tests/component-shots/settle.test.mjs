import assert from "node:assert/strict";
import test from "node:test";
import { crop, difference, parsePpm, settle, Unsettled } from "../../tools/component-shots/settle.ts";

const frame = (value, width = 4, height = 2) => ({ width, height, pixels: Buffer.alloc(width * height * 3, value) });

// Grabs follow a script of frames, one per grab, repeating the last.
function screen(...frames) {
  let index = 0;
  const grab = async () => frames[Math.min(index++, frames.length - 1)];
  return { grab, count: () => index };
}

test("parsePpm reads grim's binary PPM, header comments included", () => {
  const data = Buffer.concat([Buffer.from("P6\n# grim\n2 1\n255\n"), Buffer.from([1, 2, 3, 4, 5, 6])]);
  const parsed = parsePpm(data);
  assert.equal(parsed.width, 2);
  assert.equal(parsed.height, 1);
  assert.deepEqual([...parsed.pixels], [1, 2, 3, 4, 5, 6]);
  assert.throws(() => parsePpm(Buffer.from("P6\n2 1\n255\n\x01")), /truncated/);
  assert.throws(() => parsePpm(Buffer.from("P3\n1 1\n255\n0 0 0")), /unsupported/);
});

test("difference counts pixels past the channel tolerance and treats a size change as all changed", () => {
  const a = frame(10);
  const b = frame(10);
  b.pixels[0] = 12;
  b.pixels[4] = 20;
  assert.equal(difference(a, b), 1);
  assert.equal(difference(a, b, 1), 2);
  assert.equal(difference(a, frame(10, 2, 2)), 8);
});

test("crop takes a rectangle out of a frame", () => {
  const f = { width: 3, height: 2, pixels: Buffer.from([...Array(18).keys()]) };
  assert.deepEqual([...crop(f, { x: 1, y: 1, w: 2, h: 1 }).pixels], [12, 13, 14, 15, 16, 17]);
});

test("settle returns once consecutive grabs match", async () => {
  const s = screen(frame(0), frame(40), frame(80), frame(82), frame(80), frame(200));
  const result = await settle(s.grab, { interval: 1, frames: 3 });
  assert.equal(result.frame.pixels[0], 80);
  assert.equal(s.count(), 5);
});

test("settle first waits for the action to show, so a still screen before it starts is not mistaken for the result", async () => {
  const before = frame(0);
  const s = screen(frame(0), frame(0), frame(0), frame(0), frame(50), frame(90), frame(90), frame(90));
  const result = await settle(s.grab, { from: before, interval: 1, frames: 3 });
  assert.equal(result.changed, true);
  assert.equal(result.frame.pixels[0], 90);
});

test("settle fails when the action changes nothing within its window", async () => {
  await assert.rejects(settle(screen(frame(0)).grab, { from: frame(0), change: 30, interval: 5, frames: 2 }),
    (error) => error instanceof Unsettled && /nothing changed on screen within 30 ms/.test(error.message));
});

test("settle settles on an unchanged screen when the step allows it", async () => {
  const s = screen(frame(0));
  const result = await settle(s.grab, { from: frame(0), change: 30, interval: 5, frames: 2, still: true });
  assert.equal(result.changed, false);
  assert(result.elapsed >= 30);
});

test("settle ends early on the target frame, and only there when frames is Infinity", async () => {
  const bare = frame(40);
  const early = await settle(screen(frame(10), frame(40)).grab, { target: bare, interval: 1, frames: 5 });
  assert.equal(early.matchedTarget, true);
  const s = screen(frame(10), frame(10), frame(10), frame(10), frame(40));
  const waited = await settle(s.grab, { target: bare, frames: Infinity, interval: 1, timeout: 1000 });
  assert.equal(waited.matchedTarget, true);
  assert.equal(s.count(), 5);
});

test("settle fails loudly when the screen keeps changing", async () => {
  let n = 0;
  const grab = async () => frame((n++ * 30) % 240);
  await assert.rejects(settle(grab, { interval: 1, timeout: 40 }),
    (error) => error instanceof Unsettled && /did not settle within 40 ms \(8 pixels still changing between grabs, by up to (30|210)\/255 within 4x2\+0\+0\)/.test(error.message));
});

test("settle ignores shimmer within the channel tolerance but not past it", async () => {
  const shimmer = await settle(screen(frame(100), frame(108), frame(100), frame(106)).grab, { interval: 1, frames: 3 });
  assert.equal(shimmer.grabs, 3);
  let n = 0;
  const flicker = async () => frame(n++ % 2 ? 108 : 100);
  await assert.rejects(settle(flicker, { interval: 1, frames: 3, channel: 4, timeout: 20 }), Unsettled);
});

test("settle does not take a slow fade for a still screen", async () => {
  const fade = screen(...[0, 6, 12, 18, 24, 30, 36, 40, 40, 40].map((v) => frame(v)));
  const result = await settle(fade.grab, { interval: 1, frames: 3 });
  assert.equal(result.frame.pixels[0], 40);
});

test("settle tolerates a few changing pixels when asked", async () => {
  const noisy = (i) => { const f = frame(1); f.pixels[0] = 100 + i; return f; };
  const result = await settle(screen(noisy(0), noisy(10), noisy(20)).grab, { interval: 1, frames: 3, tolerance: 1 });
  assert.equal(result.grabs, 3);
});

test("settle honours the minimum delay and aborts with its signal", async () => {
  const started = Date.now();
  await settle(screen(frame(1)).grab, { min: 40, interval: 1, frames: 2 });
  assert(Date.now() - started >= 40);
  const controller = new AbortController();
  const pending = settle(async () => frame(Date.now() % 250), { interval: 5, timeout: 5000, signal: controller.signal });
  controller.abort();
  await assert.rejects(pending, { name: "AbortError" });
});
