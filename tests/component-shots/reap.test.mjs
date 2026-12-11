import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { mkdir, mkdtemp, rm } from "node:fs/promises";
import { join, resolve } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import test from "node:test";
import { reapStrays } from "../../tools/component-shots/lifecycle.ts";

const root = resolve(import.meta.dirname, "../..");
const alive = (pid) => { try { process.kill(pid, 0); return true; } catch { return false; } };

test("a client that left the session's process group and ignores SIGTERM is still reaped", { timeout: 10_000 }, async () => {
  await mkdir(join(root, ".tmp"), { recursive: true });
  const scratch = await mkdtemp(join(root, ".tmp", "reap-test-"));
  const spawnWith = (runtime) => spawn("sh", ["-c", "trap '' TERM; while :; do sleep 0.1; done"],
    { detached: true, stdio: "ignore", env: { ...process.env, XDG_RUNTIME_DIR: runtime } });
  const stray = spawnWith(join(scratch, "run"));
  const neighbour = spawnWith(scratch + "-other/run");
  try {
    await delay(200);
    await reapStrays(scratch + "/");
    await delay(100);
    assert.equal(alive(stray.pid), false);
    assert.equal(alive(neighbour.pid), true);
  } finally {
    for (const child of [stray, neighbour]) try { process.kill(-child.pid, "SIGKILL"); } catch {}
    await rm(scratch, { recursive: true, force: true });
  }
});
