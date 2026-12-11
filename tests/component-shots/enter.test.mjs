import assert from "node:assert/strict";
import test from "node:test";
import { enter } from "../../tools/component-shots/main.ts";

function fakeSession(failures = 0) {
  const calls = [];
  const s = {
    defaults: { ignore: [{ x: 1, y: 1, w: 9, h: 9 }], channel: 18 },
    async setWallpaper(name) {
      calls.push(["wallpaper", name, structuredClone(s.defaults)]);
      if (failures-- > 0) throw new Error("wallpaper never matched");
    },
    async reset(ignore) { calls.push(["reset", ignore]); },
  };
  return { s, calls };
}

test("enter drops the previous component's waiting rules before switching the wallpaper", async () => {
  const { s, calls } = fakeSession();
  const state = {};
  await enter(s, { name: "light-launcher", phase: "light" }, state);
  assert.deepEqual(calls[0], ["wallpaper", "pearl-morning", {}]);
  assert.equal(state.phase, "light");
});

test("a failed wallpaper switch is not recorded, so the retry switches again", async () => {
  const { s, calls } = fakeSession(1);
  const state = {};
  const component = { name: "light-launcher", phase: "light", ignore: [{ x: 0, y: 0, w: 5, h: 5 }], channel: 12 };
  await assert.rejects(enter(s, component, state), /never matched/);
  assert.equal(state.phase, undefined);
  await enter(s, component, state);
  assert.deepEqual(calls.filter(([kind]) => kind === "wallpaper").map(([, name]) => name), ["pearl-morning", "pearl-morning"]);
  assert.equal(state.phase, "light");
  assert.deepEqual(s.defaults, { ignore: component.ignore, channel: 12 });
});

test("enter leaves the wallpaper alone within a phase and resets with the component's ignored areas", async () => {
  const { s, calls } = fakeSession();
  const ignore = [{ x: 2, y: 2, w: 3, h: 3 }];
  await enter(s, { name: "launcher-search", ignore }, {});
  assert.deepEqual(calls, [["reset", ignore]]);
});


test("punch blanks ignored areas relative to the grabbed box", async () => {
  const { punch } = await import("../../tools/component-shots/main.ts");
  const frame = { width: 3, height: 2, pixels: Buffer.alloc(18, 9) };
  punch(frame, { x: 10, y: 20, w: 3, h: 2 }, [{ x: 12, y: 21, w: 5, h: 5 }, { x: 0, y: 0, w: 4, h: 4 }]);
  assert.deepEqual([...frame.pixels], [9, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9, 9, 0, 0, 0]);
});
