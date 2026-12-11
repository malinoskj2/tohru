import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { chmod, mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { join, resolve } from "node:path";
import test from "node:test";

const root = resolve(import.meta.dirname, "../..");
const sway = `#!/bin/sh
touch "$XDG_RUNTIME_DIR/sway-ipc.test" "$XDG_RUNTIME_DIR/wayland-1"
echo "$0" >> "$CAPTURE_TEST_DIR/started"
exec sleep 60
`;
const hyprland = `#!/bin/sh
echo "$0" >> "$CAPTURE_TEST_DIR/started"
echo "[ERR] wl_registry#2: error 0: invalid version for global xdg_wm_base (13): expected at most 5, got 6"
echo "terminate called after throwing an instance of 'std::runtime_error'"
echo "  what():  CBackend::create() failed!"
echo "Hyprland has crashed :("
exit 134
`;
const script = `
import { Session } from "./tools/component-shots/main.ts";
import { withSignals } from "./tools/component-shots/lifecycle.ts";
await withSignals(async () => {
  const session = new Session("/unused", "/unused");
  session.env = { ...process.env, XDG_RUNTIME_DIR: process.env.TEST_RUNTIME };
  try {
    const env = await session.mainCompositor();
    console.log(JSON.stringify({ kind: session.kind, output: env.TCS_OUTPUT, trace: session.trace }));
  } finally {
    await session.stop();
  }
});
`;

async function run(extra) {
  const temp = await mkdtemp(join(root, ".tmp", "fallback-test-"));
  const bin = join(temp, "bin");
  const runtime = join(temp, "run");
  await mkdir(bin);
  await mkdir(runtime, { mode: 0o700 });
  await writeFile(join(bin, "sway"), sway);
  await writeFile(join(bin, "Hyprland"), hyprland);
  await writeFile(join(bin, "hyprctl"), "#!/bin/sh\necho '[]'\n");
  for (const name of ["sway", "Hyprland", "hyprctl"]) await chmod(join(bin, name), 0o755);
  const env = { ...process.env, CAPTURE_TEST_DIR: temp, TEST_RUNTIME: runtime, PATH: bin + ":" + process.env.PATH };
  const child = spawn(process.execPath, ["--input-type=module", "-e", script, "--", ...extra], { cwd: root, env, stdio: ["ignore", "pipe", "pipe"] });
  let stdout = "", stderr = "";
  child.stdout.on("data", (data) => stdout += data);
  child.stderr.on("data", (data) => stderr += data);
  const code = await new Promise((resolve) => child.once("close", resolve));
  await rm(temp, { recursive: true, force: true });
  return { code, stdout, stderr };
}

test("a default Hyprland that cannot nest falls back to sway and says why", { timeout: 20_000 }, async () => {
  await mkdir(join(root, ".tmp"), { recursive: true });
  const { code, stdout, stderr } = await run([]);
  assert.equal(code, 0, stderr);
  const result = JSON.parse(stdout.trim().split("\n").at(-1));
  assert.equal(result.kind, "sway");
  assert.equal(result.output, "HEADLESS-1");
  assert.match(stderr, /nested Hyprland could not start, so the shots use plain sway/);
  assert.match(stderr, /invalid version for global xdg_wm_base/);
});

test("an explicit --compositor hyprland fails instead of falling back", { timeout: 20_000 }, async () => {
  await mkdir(join(root, ".tmp"), { recursive: true });
  const { code, stderr } = await run(["--compositor", "hyprland"]);
  assert.notEqual(code, 0);
  assert.match(stderr, /Hyprland exited at startup: .*xdg_wm_base/);
  assert.doesNotMatch(stderr, /falls? back|plain sway/);
});
