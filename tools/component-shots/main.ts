import { createServer, type Server } from "node:net";
import { randomBytes } from "node:crypto";
import { appendFileSync, chmodSync, copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { mkdir, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { basename, join, resolve } from "node:path";
import { parseArgs } from "node:util";
import { connect, notify, startSessionFakes, startSystemFakes, startTray } from "./fakes.ts";
import { COMPONENTS, type Component } from "./components.ts";

import { Processes, interruptible, reapStrays, run, signal, sleep, withSignals } from "./lifecycle.ts";
import { gallery } from "./gallery.ts";
import { defaultJobs, plan } from "./jobs.ts";
import { crop, parsePpm, settle, type Frame, type SettleOptions } from "./settle.ts";

const ROOT = resolve(import.meta.dirname, "../..");
const WIDTH = 1920;
const HEIGHT = 1080;
const BAR = 44;

let warnedFallback = false;

const { values: args } = parseArgs({
  options: {
    out: { type: "string" },
    only: { type: "string" },
    package: { type: "string" },
    runtime: { type: "string" },
    icons: { type: "string" },
    list: { type: "boolean" },
    keep: { type: "boolean" },
    audio: { type: "boolean", default: Boolean(process.env.AGENT_SANDBOX_INSTANCE) },
    compositor: { type: "string" },
    look: { type: "string", default: "/run/host-hypr" },
    jobs: { type: "string" },
    sessions: { type: "boolean" },
  },
  allowNegative: true,
});

// Hyprland's IPC sockets live at <runtime>/hypr/<62-character signature>/.socket2.sock, within the 107-byte Unix path limit
// only from a short base; a long TMPDIR (an agent's scratch directory) makes Hyprland abort at startup.
const SCRATCH = join(tmpdir(), "tcs-XXXXXX/run/hypr").length + 77 <= 107 ? tmpdir() : "/tmp";

type Box = { x: number; y: number; w: number; h: number };
const SCREEN: Box = { x: 0, y: 0, w: WIDTH, h: HEIGHT };
const BELOW_BAR: Box = { x: 0, y: BAR + 2, w: WIDTH, h: HEIGHT - BAR - 2 };

type Step = SettleOptions & { box?: Box; ignore?: Box[] };

async function must(argv: string[], env: NodeJS.ProcessEnv, timeout?: number) {
  const result = await run(argv, env, timeout);
  if (result.code) throw new Error(`${basename(argv[0])} ${argv.slice(1, 3).join(" ")} failed (${result.code}): ${result.stderr.trim().slice(0, 400)}`);
  return result.stdout;
}

async function until<T>(label: string, check: () => Promise<T | undefined | null | false>, timeout = 30_000, interval = 100): Promise<T> {
  const end = Date.now() + timeout;
  while (Date.now() < end) {
    signal.throwIfAborted();
    const value = await check();
    if (value) return value;
    await sleep(interval);
  }
  throw new Error("timed out waiting for " + label);
}

export class Session {
  scratch = mkdtempSync(join(SCRATCH, "tcs-"));
  home = join(this.scratch, "home");
  logs = join(this.scratch, "logs");
  procs: Processes;
  env: NodeJS.ProcessEnv = {};
  images = mkdtempSync(join(ROOT, ".tmp", "component-images-"));
  baseline = join(this.images, "baseline.png");
  bare?: Frame;
  chats = new Map<string, string>();
  audio = false;
  streamsWanted: boolean;
  // The running component's ignored areas and channel tolerance, applied to every wait.
  defaults: Step = {};
  trace: string[] = [];
  kind = args.compositor ?? (process.env.PATH?.split(":").some((dir) => existsSync(join(dir, "Hyprland"))) ? "hyprland" : "sway");
  private bus!: ReturnType<typeof connect>;
  private closers: (() => unknown)[] = [];

  pkg: string;
  runtime: string;
  private icons: string | undefined;

  constructor(pkg: string, runtime: string, icons: string | undefined, streams = true) {
    this.pkg = pkg;
    this.runtime = runtime;
    this.icons = icons;
    this.streamsWanted = streams;
    mkdirSync(this.logs);
    this.procs = new Processes(this.logs);
  }

  get shell() { return join(this.pkg, "share/tohru/shell"); }
  wallpaper(name: string) { return join(this.home, "Pictures/Wallpapers", `${name}.jpg`); }
  chatId(title: string) { return this.chats.get(title)!; }
  until = until;

  say = (role: string, ...requests: string[]) => run([this.runtime, "--say", role, ...requests], this.env);
  tohru = (...argv: string[]) => run([join(this.pkg, "bin/tohru"), ...argv], this.env);
  notify = (app: string, summary: string, body: string, urgency = 1, icon = "") => interruptible(notify(this.bus, app, summary, body, urgency, icon));

  private baseEnv(runDir: string): NodeJS.ProcessEnv {
    const env: NodeJS.ProcessEnv = { ...process.env };
    for (const key of Object.keys(env))
      if (/^(TOHRU_|PLEAMAR_|HYPRLAND_|SWAYSOCK|I3SOCK|NIRI_SOCKET|WAYLAND_|DISPLAY$|DBUS_|XDG_SESSION|PULSE_|PIPEWIRE_|WLR_)/.test(key)) delete env[key];
    return {
      ...env, HOME: this.home, USER: "mira", LOGNAME: "mira", HOSTNAME: "harbour-desk",
      XDG_RUNTIME_DIR: runDir, PLEAMAR_SOCKETS: join(runDir, "ipc"), PLEAMAR_GENERIC: "1",
      XDG_CONFIG_HOME: join(this.scratch, "config"), XDG_CACHE_HOME: join(this.scratch, "cache"),
      XDG_DATA_HOME: join(this.scratch, "data"), XDG_STATE_HOME: join(this.scratch, "state"),
      XDG_DATA_DIRS: [join(this.scratch, "data"), this.icons, process.env.XDG_DATA_DIRS ?? "/usr/local/share:/usr/share"].filter(Boolean).join(":"),
      WLR_BACKENDS: "headless", WLR_HEADLESS_OUTPUTS: "1", WLR_LIBINPUT_NO_DEVICES: "1", WLR_RENDERER: process.env.WLR_RENDERER ?? "gles2",
      PULSE_SERVER: "unix:" + join(runDir, "no-audio"), PIPEWIRE_REMOTE: "no-pipewire",
      TOHRU_RUNTIME: this.runtime, PATH: `${join(this.scratch, "fakebin")}:${join(this.pkg, "bin")}:${process.env.PATH}`,
    };
  }

  private runDir(dir: string) {
    mkdirSync(join(dir, "ipc"), { recursive: true, mode: 0o700 });
    chmodSync(dir, 0o700);
    return dir;
  }

  async prepare() {
    for (const dir of ["home/Pictures/Wallpapers", "home/.gemini/antigravity-cli", "config/tohru", "cache", "data/applications", "state", "fakebin", "shots"])
      mkdirSync(join(this.scratch, dir), { recursive: true, mode: 0o700 });
    const runDir = this.runDir(join(this.scratch, "run"));
    this.env = this.baseEnv(runDir);
    const audio = process.env.XDG_RUNTIME_DIR && join(process.env.XDG_RUNTIME_DIR, "pipewire-0");
    if (args.audio && audio && existsSync(audio)) {
      for (const name of ["pipewire-0", "pulse"]) symlinkSync(join(process.env.XDG_RUNTIME_DIR!, name), join(runDir, name));
      delete this.env.PULSE_SERVER;
      delete this.env.PIPEWIRE_REMOTE;
      this.audio = true;
    }
    this.env.DBUS_SESSION_BUS_ADDRESS = "unix:path=" + join(runDir, "bus");
    this.env.DBUS_SYSTEM_BUS_ADDRESS = "unix:path=" + join(runDir, "system-bus");
    this.env.TOHRU_SCREENS_DIR = join(this.images, "screens");
    writeFileSync(join(this.scratch, "config/tohru/config.toml"),
      '[assistant]\nvoice = false\nprovider = "claude"\n[assistant.discord]\nenabled = false\n[polkit]\nagent = false\n' +
      "[appearance]\ncorners = true\n[bar]\nmooncoil = false\n[wallpaper]\nenabled = true\n");
    writeFileSync(join(this.scratch, "fakebin/claude"), '#!/bin/sh\n[ "$1 $2" = "auth status" ] && { echo \'{"loggedIn": true}\'; exit 0; }\nexit 1\n', { mode: 0o755 });
    writeFileSync(join(this.scratch, "fakebin/codex"), '#!/bin/sh\n[ "$1 $2" = "login status" ] && exit 0\nexit 1\n', { mode: 0o755 });
    writeFileSync(join(this.home, ".gemini/antigravity-cli/antigravity-oauth-token"), "stand-in");
    for (const [name, categories, icon] of APPS)
      writeFileSync(join(this.scratch, "data/applications", name.toLowerCase().replaceAll(" ", "-") + ".desktop"),
        `[Desktop Entry]\nType=Application\nName=${name}\nExec=true\nIcon=${icon}\nCategories=${categories}\n`);
    await Promise.all(WALLPAPERS.map(([name, colours, seed]) => wallpaperImage(this.wallpaper(name), colours, seed, name === "pearl-morning")));
    await must(["magick", this.wallpaper("dusk-harbor"), "-gravity", "center", "-crop", "1080x1080+0+0", "+repage", "-resize", "600x600",
                "-fill", "#ffffff30", "-draw", "circle 300,300 300,120", join(this.home, "cover.png")], this.env);
    writeFileSync(join(this.scratch, "chats.json"), JSON.stringify(chats(this.chats)));
  }

  private async daemon(name: string, address: string, kind: string) {
    const socket = address.slice("unix:path=".length);
    const conf = join(this.scratch, `${name}.conf`);
    writeFileSync(conf, `<busconfig><type>${kind}</type><listen>unix:path=${socket}</listen><auth>EXTERNAL</auth>` +
      '<policy context="default"><allow send_destination="*" eavesdrop="true"/><allow eavesdrop="true"/>' +
      '<allow receive_sender="*"/><allow own="*"/></policy></busconfig>');
    this.procs.start(name, ["dbus-daemon", "--nofork", "--config-file=" + conf], this.env);
    await until(name, async () => existsSync(socket));
  }

  // A headless sway; with Hyprland, that sway only hosts a nested Hyprland drawing to its own headless output.
  private async compositor(procs: Processes, env: NodeJS.ProcessEnv, name: string, kind: string) {
    const runDir = env.XDG_RUNTIME_DIR!;
    const conf = join(runDir, "..", `${name}.conf`);
    writeFileSync(conf, `output HEADLESS-1 mode ${WIDTH}x${HEIGHT}@60Hz\noutput * bg #1e1e2e solid_color\ndefault_border none\n` +
      'seat * hide_cursor 1\nfor_window [app_id="dev.tohru.Settings"] floating enable\n');
    procs.start(name, ["sway", "--unsupported-gpu", "-c", conf], env);
    const socket = await until(`${name} IPC socket`, async () => readdirSync(runDir).find((f) => f.startsWith("sway-ipc.")), 20_000);
    const display = await until(`${name} Wayland socket`, async () => readdirSync(runDir).find((f) => /^wayland-\d+$/.test(f)), 20_000);
    const sway = { ...env, SWAYSOCK: join(runDir, socket), WAYLAND_DISPLAY: display, TCS_OUTPUT: "HEADLESS-1" };
    if (kind !== "hyprland") return sway;

    const look = args.look && existsSync(join(args.look, "look.lua"))
      ? `package.path = ${JSON.stringify(join(args.look, "?.lua"))} .. ";" .. package.path\nrequire("look")\n` : "";
    const config = join(runDir, "..", `${name}-hyprland.lua`);
    writeFileSync(config, `hl.monitor({ output = "WAYLAND-1", disabled = true })
hl.monitor({ output = "SHOTS-1", mode = "${WIDTH}x${HEIGHT}@60", position = "0x0", scale = 1 })
hl.config({
  cursor = { inactive_timeout = 0.1 },
  debug = { suppress_errors = true },
  misc = { disable_hyprland_logo = true, disable_splash_rendering = true, disable_watchdog_warning = true,
           disable_xdg_env_checks = true, allow_session_lock_restore = true },
})
${look}hl.on("hyprland.start", function() hl.exec_cmd("hyprctl output create headless SHOTS-1") end)
`);
    const { SWAYSOCK: _, PLEAMAR_GENERIC: __, ...rest } = sway;
    procs.start(`${name}-hyprland`, ["Hyprland", "--config", config], rest);
    const instance = await until(`${name} Hyprland`, async () => {
      if (!procs.alive(`${name}-hyprland`)) throw new Error(`Hyprland exited at startup: ${this.logTail(`${name}-hyprland`, /error|failed/i)}`);
      try {
        const rows = JSON.parse((await run(["hyprctl", "instances", "-j"], rest)).stdout) as { instance: string; wl_socket: string }[];
        return rows.find((row) => row.instance && row.wl_socket);
      } catch {
        return undefined;
      }
    }, 30_000);
    const hypr = { ...rest, WAYLAND_DISPLAY: instance.wl_socket, HYPRLAND_INSTANCE_SIGNATURE: instance.instance, TCS_OUTPUT: "SHOTS-1" };
    await until(`${name} Hyprland output`, async () => (await run(["hyprctl", "-j", "monitors"], hypr)).stdout.includes('"SHOTS-1"'), 20_000);
    return hypr;
  }

  // Hyprland is only the default, so a parent compositor it cannot nest in costs Hyprland, not the run.
  private async mainCompositor() {
    try {
      return await this.compositor(this.procs, this.env, "compositor", this.kind);
    } catch (error) {
      signal.throwIfAborted();
      if (this.kind !== "hyprland" || args.compositor) throw error;
      if (!warnedFallback) {
        warnedFallback = true;
        console.error("component-shots: the nested Hyprland could not start, so the shots use plain sway " +
          `(pass --compositor hyprland to fail instead): ${error instanceof Error ? error.message : error}`);
      }
      this.trace.push("Hyprland failed to start; fell back to sway");
      await this.procs.stop("compositor-hyprland");
      await this.procs.stop("compositor");
      const runDir = this.env.XDG_RUNTIME_DIR!;
      for (const entry of readdirSync(runDir))
        if (/^(wayland-\d+(\.lock)?|sway-ipc\..*|hypr)$/.test(entry)) rmSync(join(runDir, entry), { recursive: true, force: true });
      this.kind = "sway";
      return await this.compositor(this.procs, this.env, "compositor", "sway");
    }
  }

  private logTail(name: string, wanted?: RegExp) {
    try {
      const lines = readFileSync(join(this.logs, `${name}.log`), "utf8").trim().split("\n");
      const matching = wanted ? lines.filter((line) => wanted.test(line)) : [];
      return (matching.length ? matching : lines).slice(-4).join(" | ").slice(-600);
    } catch {
      return "no log";
    }
  }

  private async windows(): Promise<number> {
    if (this.env.HYPRLAND_INSTANCE_SIGNATURE) {
      const clients = await run(["hyprctl", "-j", "clients"], this.env);
      return clients.code ? -1 : (JSON.parse(clients.stdout) as unknown[]).length;
    }
    const tree = await run(["swaymsg", "-t", "get_tree"], this.env);
    return tree.code ? -1 : (tree.stdout.match(/"app_id": "foot"/g) ?? []).length;
  }

  private async workspaceWindows() {
    if ((await run(["sh", "-c", "command -v foot"], this.env)).code) return;
    const hypr = Boolean(this.env.HYPRLAND_INSTANCE_SIGNATURE);
    // -1 means the compositor did not answer yet.
    let count = await until("the window list", async () => {
      const now = await this.windows();
      return now >= 0 && { now };
    }, 15_000).then(({ now }) => now);
    for (const ws of [2, 3, 5, 1]) {
      if (hypr) await run(["hyprctl", "eval", `hl.dispatch(hl.dsp.focus({ workspace = ${ws} }))`], this.env);
      else await run(["swaymsg", `workspace ${ws}`], this.env);
      if (ws === 1) break;
      this.procs.start(`window-${ws}`, ["foot", "sleep", "infinity"], this.env);
      const before = count;
      // Each window must map before the next workspace takes focus, or it opens there instead.
      count = await until(`a window on workspace ${ws}`, async () => {
        const now = await this.windows();
        return now > before && { now };
      }, 15_000).then(({ now }) => now);
    }
  }

  async start() {
    await this.daemon("session-bus", this.env.DBUS_SESSION_BUS_ADDRESS!, "session");
    await this.daemon("system-bus", this.env.DBUS_SYSTEM_BUS_ADDRESS!, "system");
    const ownBus = (address: string) => {
      signal.throwIfAborted();
      const bus = connect(address);
      this.closers.push(() => bus.disconnect());
      return bus;
    };
    await interruptible(startSystemFakes(ownBus(this.env.DBUS_SYSTEM_BUS_ADDRESS!)));
    await interruptible(startSessionFakes(ownBus(this.env.DBUS_SESSION_BUS_ADDRESS!), join(this.home, "cover.png")));
    this.bus = ownBus(this.env.DBUS_SESSION_BUS_ADDRESS!);
    this.env = await this.mainCompositor();
    await must([join(this.pkg, "bin/tohru-assistant"), "import", join(this.scratch, "chats.json"), "--replace", "--yes"], this.env);
    await this.workspaceWindows();
    this.procs.start("notifications", [join(this.pkg, "bin/tohru-notifications-run")], this.env);
    this.procs.start("wallpaper", [join(this.pkg, "bin/tohru-wallpaper"), "serve"], this.env);
    this.procs.start("bar", [join(this.pkg, "bin/tohru-run")], this.env);
    this.procs.start("launcher", [join(this.pkg, "bin/tohru-launcher-run")], this.env);
    this.procs.start("session", [join(this.pkg, "bin/tohru-session-run")], this.env);
    await until("the bar", async () => {
      const status = await this.tohru("status", "--json");
      return status.code === 0 && status.stdout.trim().startsWith("{");
    }, 60_000);
    if (this.audio && this.streamsWanted) await this.streams();
    await until("the tray watcher", () => interruptible(startTray(() => ownBus(this.env.DBUS_SESSION_BUS_ADDRESS!))).catch(() => undefined), 30_000);
    await this.setWallpaper("dusk-harbor");
  }

  // Silent playback, so the sound panel has apps to list; nothing here changes a volume.
  private async streams() {
    const silence = join(this.scratch, "silence.wav");
    await must(["ffmpeg", "-loglevel", "error", "-y", "-f", "lavfi", "-i", "anullsrc=r=48000:cl=stereo", "-t", "3600", silence], this.env, 60_000);
    for (const app of ["Firefox", "Spotify"])
      this.procs.start(`stream-${app}`, ["paplay", `--client-name=${app}`, `--stream-name=${app} audio`, `--property=application.name=${app}`,
        `--property=application.icon_name=${app.toLowerCase()}`, silence], this.env);
    await sleep(1000);
  }

  // Done when the middle of the screen, clear of the bar and panels, shows the wallpaper image itself.
  async setWallpaper(name: string) {
    this.bare = undefined;
    await this.reset();
    const middle = { x: 200, y: 300, w: 1520, h: 600 };
    const image = await run(["magick", this.wallpaper(name), "-crop", `${middle.w}x${middle.h}+${middle.x}+${middle.y}`, "+repage", "ppm:-"], this.env, 30_000, true);
    if (image.code) throw new Error(`magick could not read the ${name} wallpaper: ${image.stderr.trim().slice(0, 300)}`);
    await until("the wallpaper owner", async () =>
      (await run([join(this.pkg, "bin/tohru-wallpaper"), "apply", this.env.TCS_OUTPUT!, this.wallpaper(name)], this.env)).code === 0, 30_000);
    await this.settle(`wallpaper ${name}`, { box: middle, target: parsePpm(image.stdout), tolerance: 500, frames: Infinity, timeout: 20_000 });
    // The wallpaper can be drawn a second time just after it first appears; the bare desktop must outlast that.
    await this.settle(`wallpaper ${name} still`, { box: BELOW_BAR, frames: 15 });
    await this.reset();
    this.bare = await this.frame();
    await this.grab(this.env, this.baseline);
  }

  async frame(box: Box = SCREEN, ignore: Box[] = [], env = this.env): Promise<Frame> {
    const out = await run(["grim", "-t", "ppm", "-g", `${box.x},${box.y} ${box.w}x${box.h}`, "-"], env, 20_000, true);
    if (out.code) throw new Error(`grim failed (${out.code}): ${out.stderr.trim().slice(0, 300)}`);
    return punch(parsePpm(out.stdout), box, ignore);
  }

  // Waits until the screen stops changing; `from` (the screen before an action) makes it first wait for that action to show.
  async settle(label: string, step: Step & { env?: NodeJS.ProcessEnv } = {}) {
    const { box, ignore, env, ...options } = { ...this.defaults, ...step };
    const result = await settle(() => this.frame(box, ignore, env), { signal, ...options });
    this.trace.push(`${label}: ${result.elapsed} ms, ${result.grabs} grabs${options.from && !result.changed ? ", no change" : ""}` +
      (result.matchedTarget ? ", bare desktop" : ""));
    return result.frame;
  }

  // Runs an action and waits for what it shows to settle.
  async step(label: string, action: () => Promise<unknown>, options: Step = {}) {
    const from = await this.frame(options.box, options.ignore ?? this.defaults.ignore);
    await action();
    return this.settle(label, { from, ...options });
  }

  grab(env: NodeJS.ProcessEnv, file: string) {
    return must(["grim", "-o", env.TCS_OUTPUT!, file], env);
  }

  async reset(ignore: Box[] = []) {
    await Promise.all([
      this.tohru("panel", "close"), this.tohru("assistant", "close"), this.tohru("launcher", "close"),
      this.tohru("notifications", "close"), this.tohru("session", "close"),
      this.say("tohru", "emit assistant_menu_close", "fact osd_open false", "fact ai_streaming false", "fact ai_ready false",
               "fact ai_listening false", "fact ai_voice_failed false"),
    ]);
    // Below the bar, whose clock would otherwise keep the screen from ever matching the bare desktop.
    await this.settle("reset", { box: BELOW_BAR, min: 100, frames: 4, target: this.bare && punch(crop(this.bare, BELOW_BAR), BELOW_BAR, ignore), ignore });
  }

  // The area that differs from the bare desktop, below the bar (whose clock ticks).
  private async changed(shot: string): Promise<{ box: Box; pixels: number }> {
    const top = BAR + 2;
    const out = await must(["magick", this.baseline, shot, "-compose", "difference", "-composite", "-crop", `${WIDTH}x${HEIGHT - top}+0+${top}`, "+repage",
      "-colorspace", "gray", "-threshold", "6%", "-format", "%@ %[fx:round(mean*w*h)]", "info:"], this.env);
    const [geometry, pixels] = out.trim().split(" ");
    const [, w, h, x, y] = geometry.match(/(\d+)x(\d+)\+(\d+)\+(\d+)/)!.map(Number);
    return { box: { w, h, x, y: y + top }, pixels: Number(pixels) };
  }

  async capture(component: Component, file: string) {
    const raw = join(this.images, `${component.name}.png`);
    await this.grab(this.env, raw);
    const crop = component.crop ?? "diff";
    if (crop === "full") return copyFileSync(raw, file);
    let box = crop as Box;
    if (crop === "diff") {
      const { box: found, pixels } = await this.changed(raw);
      if (pixels < (component.minChanged ?? 1500)) throw new Error(`nothing appeared on screen (${pixels} pixels changed)`);
      const pad = 28;
      const y = found.y < 140 ? 0 : Math.max(0, found.y - pad);
      const x = Math.max(0, found.x - pad);
      box = { x, y, w: Math.min(WIDTH, found.x + found.w + pad) - x, h: Math.min(HEIGHT, found.y + found.h + pad) - y };
    }
    await must(["magick", raw, "-crop", `${box.w}x${box.h}+${box.x}+${box.y}`, "+repage", file], this.env);
  }

  // A short-lived compositor of its own, for scenes that take over the whole session.
  async isolated<T>(name: string, kind: string, body: (env: NodeJS.ProcessEnv, procs: Processes, root: string, from: Frame) => Promise<T>) {
    // Hyprland appends its instance signature to XDG_RUNTIME_DIR for its Unix sockets.
    const root = mkdtempSync(join(SCRATCH, "tc-"));
    const procs = new Processes(this.logs);
    try {
      const env = await this.compositor(procs, { ...this.baseEnv(this.runDir(join(root, "run"))),
        DBUS_SESSION_BUS_ADDRESS: "unix:path=" + join(root, "no-bus"), DBUS_SYSTEM_BUS_ADDRESS: "unix:path=" + join(root, "no-bus") }, name, kind === "session" ? this.kind : kind);
      const from = await this.frame(SCREEN, this.defaults.ignore, env);
      procs.start(`${name}-background`, ["swaybg", "-o", env.TCS_OUTPUT!, "-i", this.wallpaper("dusk-harbor"), "-m", "fill"], env);
      const background = await this.settle(`${name} background`, { env, from });
      return await body(env, procs, root, background);
    } finally {
      await procs.stop();
      await reapStrays(root + "/");
      await rm(root, { recursive: true, force: true });
    }
  }

  greetd(socket: string): Server {
    const server = createServer((conn) => {
      let buffer = Buffer.alloc(0);
      conn.on("data", (chunk) => {
        buffer = Buffer.concat([buffer, chunk]);
        while (buffer.length >= 4 && buffer.length >= 4 + buffer.readUInt32LE(0)) {
          const length = buffer.readUInt32LE(0);
          const request = JSON.parse(buffer.subarray(4, 4 + length).toString());
          buffer = buffer.subarray(4 + length);
          const reply = request.type === "create_session"
            ? { type: "auth_message", auth_message_type: "secret", auth_message: "Password: " }
            : { type: "error", error_type: "auth_error", description: "Sign-in is disabled in this capture" };
          const body = Buffer.from(JSON.stringify(reply));
          const header = Buffer.alloc(4);
          header.writeUInt32LE(body.length);
          conn.write(Buffer.concat([header, body]));
        }
      });
      conn.on("error", () => {});
    });
    server.listen(socket);
    return server;
  }

  async stop() {
    await this.procs.stop();
    await reapStrays(this.scratch + "/");
    for (const close of this.closers) try { close(); } catch {}
    rmSync(this.env.TOHRU_SCREENS_DIR ?? join(this.scratch, "screens"), { recursive: true, force: true });
    if (args.keep) console.log("kept scratch " + this.scratch);
    else {
      await rm(this.scratch, { recursive: true, force: true });
      await rm(this.images, { recursive: true, force: true });
    }
  }
}

const WALLPAPERS: [string, [string, string, string], number][] = [
  ["dusk-harbor", ["#1d1837", "#8a4570", "#f2a86e"], 3], ["tidepool", ["#06202b", "#1f6f78", "#a8e0d1"], 7],
  ["aurora-drift", ["#0b1026", "#2e5c8a", "#9be7c4"], 11], ["ember-dunes", ["#2a0f12", "#a3432f", "#f6c177"], 19],
  ["lavender-mist", ["#1e1a2e", "#6c5b9e", "#e0c3fc"], 23], ["moss-glade", ["#0f1d14", "#3e6b48", "#d9e8a6"], 29],
  ["pearl-morning", ["#9db4d8", "#e9d3e6", "#fbf4ec"], 41],
];

function wallpaperImage(file: string, [a, b, c]: [string, string, string], seed: number, brightTop: boolean) {
  return must(["magick", "(", "-size", "480x270", "-seed", String(seed), "plasma:fractal", "-blur", "0x14", "-colorspace", "gray", "-auto-level", ")",
    "(", "-size", "480x270", "gradient:white-black", ")", "-compose", "blend", "-define", "compose:args=55", "-composite",
    "-colorspace", "sRGB", "-type", "TrueColor",
    "(", "-size", "1x3", `xc:${a}`, `xc:${b}`, `xc:${c}`, "-append", "-filter", "cubic", "-resize", "1x256!", "-flip", ")", "-clut",
    ...(brightTop ? ["-flip"] : []), "-resize", `${WIDTH}x${HEIGHT}!`, "-quality", "92", file], process.env, 60_000);
}

const APPS: [string, string, string][] = [
  ["Firefox", "Network;WebBrowser;", "firefox"], ["Files", "System;FileManager;", "org.gnome.Nautilus"],
  ["Terminal", "System;TerminalEmulator;", "utilities-terminal"], ["Blender", "Graphics;3DGraphics;", "blender"],
  ["GIMP", "Graphics;2DGraphics;", "gimp"], ["Inkscape", "Graphics;VectorGraphics;", "inkscape"], ["Krita", "Graphics;2DGraphics;", "krita"],
  ["VS Code", "Development;IDE;", "vscode"], ["Zed", "Development;TextEditor;", "dev.zed.Zed"], ["Neovim", "Development;TextEditor;", "nvim"],
  ["mpv", "AudioVideo;Video;Player;", "mpv"], ["Spotify", "AudioVideo;Audio;Player;", "spotify-client"],
  ["OBS Studio", "AudioVideo;Recorder;", "com.obsproject.Studio"], ["Kdenlive", "AudioVideo;Video;", "kdenlive"],
  ["Thunderbird", "Network;Email;", "thunderbird"], ["Discord", "Network;InstantMessaging;", "discord"],
  ["LibreOffice Writer", "Office;WordProcessor;", "libreoffice-writer"], ["LibreOffice Calc", "Office;Spreadsheet;", "libreoffice-calc"],
  ["Obsidian", "Office;", "obsidian"], ["Calculator", "Utility;Calculator;", "accessories-calculator"],
  ["Settings", "Settings;System;", "preferences-system"], ["System Monitor", "System;Monitor;", "utilities-system-monitor"],
  ["Steam", "Game;", "steam"], ["Image Viewer", "Graphics;Viewer;", "eog"], ["Audacity", "AudioVideo;Audio;AudioEditor;", "audacity"],
  ["Chromium", "Network;WebBrowser;", "chromium"],
];

function chats(ids: Map<string, string>) {
  const now = Math.floor(Date.now() / 1000);
  const hex = () => randomBytes(16).toString("hex");
  const conversation = (title: string, provider: string, age: number, turns: [string, string][], voice = false) => {
    const start = now - age;
    const id = hex();
    ids.set(title, id);
    return { id, title, provider, created: start, updated: start + 60 * turns.length, voice, forgotten: false, remembered: false, sessions: {},
             turns: turns.map(([role, text], i) => ({ id: hex(), role, text, time: start + 30 * i, provider, voice, stopped: false, error: "", delivery: "" })) };
  };
  const conversations = [
    conversation("Sourdough starter schedule", "claude", 400, [
      ["user", "My sourdough starter smells a bit like nail polish. Is it ruined?"],
      ["assistant", "Not ruined at all — that sharp, acetone-like smell just means it's **hungry**. The yeast has run through its food and is producing more ethyl acetate.\n\nTry this for a couple of days:\n\n1. Discard all but about 50 g.\n2. Feed it 1:2:2 (starter : flour : water) by weight.\n3. Keep it somewhere warm, around 24–26 °C.\n4. Feed every 12 hours until it doubles reliably within 6 hours.\n\nI've watched bakers fuss over starters for a few centuries now; they're far hardier than they look."],
      ["user", "Should I switch to rye flour for the feeds?"],
      ["assistant", "A little rye helps a sluggish starter — it carries more enzymes and wild yeast. Swap in **20–30 % rye** for the next few feeds and you should see a livelier rise. You can go back to plain white once it's doubling on schedule."],
    ]),
    conversation("Hiking route near the coast", "codex", 86_400 + 3000, [
      ["user", "Plan a half-day coastal hike, around 12 km, with a café stop."],
      ["assistant", "Here's a loop that fits: start at the harbour car park, follow the cliff path north for 5 km to the lighthouse, stop at the café by the cove, then return inland through the pine woods. Total about 11.8 km with roughly 280 m of climbing."],
    ]),
    conversation("Rename photos by date", "claude", 3 * 86_400, [
      ["user", "How can I rename a folder of photos by the date they were taken?"],
      ["assistant", "Use `exiftool`:\n\n```sh\nexiftool '-FileName<DateTimeOriginal' -d '%Y-%m-%d_%H%M%S%%-c.%%e' ~/Pictures/trip\n```\n\nThe `%-c` adds a counter when two photos share a second."],
    ]),
    conversation("Weekend pasta ideas", "agy", 9 * 86_400, [
      ["user", "Something cosy with mushrooms for Saturday?"],
      ["assistant", "A brown-butter mushroom orecchiette with sage and a little lemon zest — rich, earthy and ready in about 25 minutes."],
    ], true),
    conversation("Explain Wayland layer shell", "claude", 16 * 86_400, [
      ["user", "What is the wlr layer shell protocol for?"],
      ["assistant", "It lets clients such as bars, docks, wallpapers and lock screens place surfaces on fixed layers (background, bottom, top, overlay), anchor them to screen edges and reserve exclusive zones."],
    ]),
  ];
  return { format: "tohru-assistant-export", schema: 1, conversations, summaries: [], relationship: {},
           memories: [{ id: hex(), kind: "preference", text: "Prefers metric units in recipes", source_conversation: conversations[0].id,
                        created: now - 400, updated: now - 400, confidence: 0.9 }] };
}

export async function contactSheet(out: string, shots: { component: Component; file: string }[]) {
  const fonts = (await run(["magick", "-list", "font"], process.env)).stdout.match(/glyphs: (\S+\.ttf)/g)?.map((m) => m.slice(8)) ?? [];
  const font = fonts.find((f) => /DejaVuSans\.ttf$|NotoSans-Regular\.ttf$/.test(f)) ?? fonts[0];
  const tiles = shots.flatMap(({ component, file }) => ["-label", component.name, file]);
  await must(["magick", "montage", ...(font ? ["-font", font] : []), "-background", "#181825", "-fill", "#cdd6f4", "-pointsize", "16",
              ...tiles, "-tile", "8x", "-geometry", "440x280>+12+10", "-title", `Tohru components (${shots.length})`, join(out, "all.png")],
             process.env, 300_000);
}

type Phase = { phase?: string };

// Blanks the ignored areas of a frame taken from `box`, so they always compare equal.
export function punch(frame: Frame, box: Box, ignore: Box[]): Frame {
  for (const hole of ignore) {
    const x0 = Math.max(0, hole.x - box.x), x1 = Math.min(frame.width, hole.x + hole.w - box.x);
    for (let y = Math.max(0, hole.y - box.y); y < Math.min(frame.height, hole.y + hole.h - box.y); y++)
      if (x1 > x0) frame.pixels.fill(0, (y * frame.width + x0) * 3, (y * frame.width + x1) * 3);
  }
  return frame;
}

// Readies the session for a component. The previous component's waiting rules are dropped first, and the wallpaper's
// phase is only recorded once the switch has finished, so a failed switch is tried again rather than skipped.
export async function enter(s: Pick<Session, "defaults" | "setWallpaper" | "reset">, component: Component, state: Phase) {
  s.defaults = {};
  if (component.phase !== state.phase) {
    await s.setWallpaper(component.phase === "light" ? "pearl-morning" : "dusk-harbor");
    state.phase = component.phase;
  }
  await s.reset(component.ignore);
  s.defaults = { ignore: component.ignore, channel: component.channel };
}

async function shoot(s: Session, index: number, group: Component[], out: string, captured: Map<Component, string>,
                     failed: { name: string; reason: string }[], timings: string[]) {
  const tag = `[${index}]`;
  const log = (line: string) => {
    timings.push(line);
    appendFileSync(join(out, "timings.txt"), line + "\n");
  };
  const since = Date.now();
  try {
    await s.prepare();
    await s.start();
    log(`${tag} startup ${((Date.now() - since) / 1000).toFixed(1)} s` + s.trace.map((line) => `\n      ${line}`).join(""));
    const state: Phase = {};
    for (const component of group) {
      const file = join(out, `${component.name}.png`);
      const began = Date.now();
      let reason = "";
      for (let attempt = 0; attempt < 2; attempt++) {
        const mark = s.trace.length;
        try {
          await enter(s, component, state);
          await component.run(s);
          if (component.capture) await component.capture(s, file);
          else await s.capture(component, file);
          if (!existsSync(file)) throw new Error("no image was written");
          reason = "";
        } catch (error) {
          signal.throwIfAborted();
          reason = error instanceof Error ? error.message : String(error);
        } finally {
          if (!signal.aborted) await component.after?.(s).catch(() => {});
        }
        log(`${tag} ${component.name}${attempt ? " (retry)" : ""} ${((Date.now() - began) / 1000).toFixed(1)} s` +
          (reason ? ` FAILED: ${reason}` : "") + s.trace.slice(mark).map((line) => `\n      ${line}`).join(""));
        if (!reason) break;
      }
      if (reason) {
        failed.push({ name: component.name, reason });
        console.log(`${tag} ${component.name} FAILED: ${reason}`);
      } else {
        captured.set(component, file);
        console.log(`${tag} ${component.name} ok (${((Date.now() - began) / 1000).toFixed(1)} s)`);
      }
    }
  } catch (error) {
    signal.throwIfAborted();
    const reason = "the session failed: " + (error instanceof Error ? error.message : String(error));
    console.error(`${tag} ${reason}`);
    for (const c of group)
      if (!captured.has(c) && !failed.some((f) => f.name === c.name)) failed.push({ name: c.name, reason });
  } finally {
    await s.stop();
  }
}

async function main() {
  if (args.list) {
    for (const c of COMPONENTS) console.log(`${c.name.padEnd(32)} ${c.group.padEnd(18)} ${c.description}`);
    return;
  }
  const filters = args.only?.split(",").map((f) => f.trim()).filter(Boolean) ?? [];
  const selected = COMPONENTS.filter((c) => !filters.length || filters.some((f) => c.name.includes(f)));
  if (!selected.length) throw new Error(`no component matches --only ${args.only}; --list shows them`);
  const jobs = args.jobs ? Number(args.jobs) : defaultJobs();
  if (!Number.isInteger(jobs) || jobs < 1) throw new Error(`--jobs takes a positive whole number, not ${args.jobs}`);
  // A session takes seconds to start, so a short --only run without --jobs keeps a few components in each.
  const groups = plan(selected, args.jobs ? jobs : Math.min(jobs, Math.ceil(selected.length / 6)));
  if (args.sessions) return console.log(groups.length);
  if (!args.package || !args.runtime) throw new Error("pass --package and --runtime; tools/component-shots.sh does this");
  const out = resolve(args.out ?? join(ROOT, ".tmp/component-shots", new Date().toISOString().slice(0, 19).replace(/[:T]/g, "-")));
  mkdirSync(out, { recursive: true });
  await mkdir(join(ROOT, ".tmp"), { recursive: true });
  signal.throwIfAborted();
  const captured = new Map<Component, string>();
  const failed: { name: string; reason: string }[] = [];
  const timings: string[] = [];
  const started = Date.now();
  const sessions = groups.map((group) => new Session(resolve(args.package!), resolve(args.runtime!), args.icons && resolve(args.icons),
                                                     group.some((c) => c.audio)));
  console.log(`${selected.length} components in ${groups.length} session${groups.length === 1 ? "" : "s"} (${groups.map((g) => g.length).join(", ")})`);
  await Promise.all(groups.map((group, index) => shoot(sessions[index], index + 1, group, out, captured, failed, timings)));
  const done = selected.flatMap((component) => captured.has(component) ? [{ component, file: captured.get(component)! }] : []);
  failed.sort((a, b) => selected.findIndex((c) => c.name === a.name) - selected.findIndex((c) => c.name === b.name));
  const session = (line: string) => Number(line.slice(1, line.indexOf("]")));
  writeFileSync(join(out, "timings.txt"), timings.sort((a, b) => session(a) - session(b)).join("\n") + `\ntotal ${((Date.now() - started) / 1000).toFixed(1)} s\n`);
  if (done.length) await contactSheet(out, done).catch((error) => failed.push({ name: "all.png", reason: error.message }));
  const commit = (await run(["git", "-C", ROOT, "rev-parse", "--short", "HEAD"], process.env)).stdout.trim();
  writeFileSync(join(out, "manifest.json"), JSON.stringify({
    created: new Date().toISOString(), commit,
    components: done.map(({ component, file }) => ({ name: component.name, group: component.group, description: component.description, file: basename(file) })),
    failed,
  }, null, 1) + "\n");
  const hasGrid = done.length > 0 && !failed.some((failure) => failure.name === "all.png");
  await writeFile(join(out, "index.html"), gallery(done.map(({ component }) => component), failed, hasGrid));
  console.log(`\n${done.length} captured in ${out}` + (hasGrid ? `\ncontact sheet: ${join(out, "all.png")}` : ""));
  if (failed.length) {
    const lines = new Map<string, string[]>();
    for (const f of failed) lines.set(f.reason, [...(lines.get(f.reason) ?? []), f.name]);
    console.error(`${failed.length} failed:\n` + [...lines].map(([reason, names]) => `  ${names.join(", ")}: ${reason}`).join("\n"));
    process.exitCode = 1;
  }
}

if (import.meta.main) withSignals(main).catch((error) => {
  console.error(error instanceof Error ? error.message : error);
  process.exitCode = 2;
});
