import assert from "node:assert/strict";
import test from "node:test";
import { COMPONENTS } from "../../tools/component-shots/components.ts";
import { defaultJobs, plan } from "../../tools/component-shots/jobs.ts";

const names = (sessions) => sessions.map((session) => session.map((item) => item.name));
const C = (name, extra = {}) => ({ name, ...extra });

test("plan balances components by cost across the sessions", () => {
  const items = [C("a", { cost: 3 }), C("b"), C("c"), C("d", { cost: 2 }), C("e")];
  const sessions = plan(items, 2);
  assert.deepEqual(sessions.map((s) => s.reduce((sum, item) => sum + (item.cost ?? 1), 0)).sort(), [4, 4]);
  assert.deepEqual(names(sessions).flat().sort(), ["a", "b", "c", "d", "e"]);
});

test("plan keeps a chain in one session in listed order and every session in listed order", () => {
  const items = [C("x"), C("d1", { chain: "d" }), C("y"), C("d2", { chain: "d" }), C("z"), C("d3", { chain: "d" })];
  for (const jobs of [1, 2, 3, 4]) {
    const sessions = names(plan(items, jobs));
    const holder = sessions.find((s) => s.includes("d1"));
    assert.deepEqual(holder.filter((n) => n.startsWith("d")), ["d1", "d2", "d3"]);
    for (const s of sessions) assert.deepEqual(s, items.map((i) => i.name).filter((n) => s.includes(n)));
  }
});

test("plan puts every audio component, and the chains they belong to, in one session", () => {
  const items = [C("sound", { audio: true }), C("other"), C("l1", { chain: "light" }), C("light-sound", { chain: "light", audio: true }), C("x"), C("y")];
  const sessions = names(plan(items, 4));
  const audio = sessions.filter((s) => s.includes("sound") || s.includes("light-sound") || s.includes("l1"));
  assert.equal(audio.length, 1);
  assert.deepEqual(audio[0].filter((n) => n !== "other" && n !== "x" && n !== "y"), ["sound", "l1", "light-sound"]);
});

test("plan never makes empty sessions or more sessions than units", () => {
  assert.equal(plan([C("a"), C("b", { chain: "k" }), C("c", { chain: "k" })], 8).length, 2);
  assert.equal(plan([C("a")], 0).length, 1);
});

test("the component list splits with dragon, light and audio state kept together", () => {
  const sessions = plan(COMPONENTS, 4);
  assert.equal(sessions.length, 4);
  assert.equal(sessions.flat().length, COMPONENTS.length);
  const holding = (predicate) => sessions.filter((s) => s.some(predicate)).length;
  assert.equal(holding((c) => c.name.startsWith("dragon-")), 1);
  assert.equal(holding((c) => c.phase === "light"), 1);
  assert.equal(holding((c) => c.audio), 1);
  const dragon = sessions.find((s) => s.some((c) => c.name.startsWith("dragon-"))).filter((c) => c.name.startsWith("dragon-"));
  assert.equal(dragon.at(-1).name, "dragon-pose-15");
});

test("defaultJobs scales with CPUs up to four", () => {
  assert.equal(defaultJobs(2), 1);
  assert.equal(defaultJobs(8), 2);
  assert.equal(defaultJobs(64), 4);
});

test("the picked calendar day is never today's cell, which would draw nothing new", async () => {
  const { pickedCell } = await import("../../tools/component-shots/components.ts");
  assert.equal(pickedCell(new Date(2026, 11, 17, 12)), 19);
  assert.equal(pickedCell(new Date(2026, 11, 11, 12)), 18);
  for (let day = 1; day <= 31; day++) {
    const now = new Date(2026, 11, day, 12);
    assert.notEqual(pickedCell(now), new Date(2026, 11, 1).getDay() + day - 1);
  }
});
