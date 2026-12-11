import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { mkdtemp, mkdir, readFile, writeFile, rm, readdir } from "node:fs/promises";
import { join, resolve } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import test from "node:test";

const root = resolve(import.meta.dirname, "../..");
const tool = join(root, "tools/component-shots");
const fixture = `#!/bin/sh
trap '' TERM INT
echo "$$ $0" >> "$CAPTURE_TEST_DIR/children"
case "$0" in
  */sway) touch "$XDG_RUNTIME_DIR/sway-ipc.test" "$XDG_RUNTIME_DIR/wayland-1";;
  */grim) grep -q swaybg "$CAPTURE_TEST_DIR/children" && pixel='\\377' || pixel='\\000'
    printf "P6\n1 1\n255\n$pixel$pixel$pixel"; exit 0;;
esac
exec sleep 60
`;
const isolated = `
import { Session } from "./tools/component-shots/main.ts";
import { sleep, withSignals } from "./tools/component-shots/lifecycle.ts";
import { writeFileSync } from "node:fs";
await withSignals(async () => {
  const session = new Session("/unused", "/unused");
  try {
    session.procs.start("outer", ["outer"], process.env);
    await session.isolated("lock", "sway", async (env, procs) => {
      procs.start("lock", ["lock"], env);
      writeFileSync(process.env.CAPTURE_TEST_DIR + "/ready", "ready");
      await sleep(100);
      procs.start("unexpected", ["unexpected"], env);
    });
  } finally {
    await session.stop();
  }
});
`;
for (const [phase, jobs] of [["startup", 1], ["startup", 2], ["isolated", 1]]) {
  // Each session's preparation starts seven wallpaper renders.
  const expected = 7 * jobs;
  test(`signal during ${phase}${phase === "startup" ? ` with ${jobs} session${jobs > 1 ? "s" : ""}` : ""} reaps every scope and stops further launches`, { timeout: 15_000 }, async () => {
    await mkdir(join(root, ".tmp"), { recursive: true });
    const temp = await mkdtemp(join(root, ".tmp", "cancel-test-"));
    const bin = join(temp, "bin");
    await mkdir(bin);
    for (const name of ["magick", "sway", "swaybg", "grim", "outer", "lock", "unexpected"]) {
      await writeFile(join(bin, name), fixture, { mode: 0o755 });
    }
    const env = { ...process.env, CAPTURE_TEST_DIR: temp, PATH: bin + ":" + process.env.PATH };
    const args = phase === "startup"
      ? [join(tool, "main.ts"), "--package", temp, "--runtime", "/unused", "--out", join(temp, "out"), "--jobs", String(jobs)]
      : ["--input-type=module", "-e", isolated];
    const child = spawn(process.execPath, args, { cwd: root, env, stdio: ["ignore", "ignore", "pipe"] });
    let errors = "";
    child.stderr.on("data", data => errors += data);
    const exit = new Promise(resolve => child.once("close", resolve));
    try {
      const children = async () => (await readFile(join(temp, "children"), "utf8").catch(() => "")).trim();
      let before = "";
      for (let i = 0; i < 500; ++i) {
        before = await children();
        if (phase === "startup" ? before.split("\n").length === expected : before.includes("/lock")) break;
        assert.equal(child.exitCode, null, errors);
        await delay(10);
      }
      assert(phase === "startup" ? before.split("\n").length === expected : before.includes("/lock"), errors);
      child.kill(phase === "startup" ? "SIGTERM" : "SIGINT");
      assert.equal(await exit, 130, errors);
      assert.equal(await children(), before, "more fixture processes started after cancellation");
      for (const row of before.split("\n")) {
        assert.throws(() => process.kill(Number(row.split(" ")[0]), 0), { code: "ESRCH" });
      }
      if (phase === "startup") assert.deepEqual(await readdir(join(temp, "out")), []);
    } finally {
      if (child.exitCode === null && child.signalCode === null) child.kill("SIGTERM");
      await exit;
      await rm(temp, { recursive: true, force: true });
    }
  });
}
