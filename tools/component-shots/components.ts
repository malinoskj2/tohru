import { connect as socket } from "node:net";
import { existsSync, mkdirSync, readFileSync, readdirSync, symlinkSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { sleep } from "./lifecycle.ts";
import type { Session } from "./main.ts";

type Box = { x: number; y: number; w: number; h: number };

export type Component = {
  name: string;
  group: string;
  description: string;
  phase?: "light";
  crop?: "diff" | "full" | Box;
  minChanged?: number;
  run(s: Session): Promise<unknown>;
  capture?(s: Session, file: string): Promise<unknown>;
  after?(s: Session): Promise<unknown>;
};

const ROOT = resolve(import.meta.dirname, "../..");

const BAR = { x: 0, y: 0, w: 1920, h: 44 };
const DRAGON = { x: 1480, y: 760, w: 440, h: 320 };
const SOURDOUGH = "Sourdough starter schedule";

async function panel(s: Session, name: string, ...events: string[]) {
  await s.tohru("panel", "open", name);
  await sleep(1300);
  for (const event of events) {
    await s.say("tohru", `emit ${event}`);
    await sleep(1500);
  }
  await sleep(900);
}

async function toasts(s: Session) {
  await s.notify("Calendar", "Design review in 15 minutes", "Studio B · with the motion team", 1, "x-office-calendar");
  await sleep(400);
  await s.notify("Thunderbird", "Mira Okafor", "Sent you the harbour photos — the lantern shots came out great.", 1, "thunderbird");
  await sleep(400);
  await s.notify("Syncthing", "Sync complete", "Folder “Sketchbook” is up to date on all 3 devices.", 0, "syncthing");
  await sleep(1500);
}

async function filledCentre(s: Session) {
  await toasts(s);
  await s.notify("Steam", "Download complete", "Moonlit Isles is ready to play.", 1, "steam");
  await sleep(9000);
}

const clearNotifications = (s: Session) => s.tohru("notifications", "clear");

async function chat(s: Session, title = SOURDOUGH) {
  await s.tohru("assistant", "show", s.chatId(title));
  await sleep(2500);
}

async function osd(s: Session, facts: string[]) {
  await s.say("tohru", ...facts, "fact osd_open true");
  await sleep(800);
}

async function settings(s: Session, category: number) {
  await s.tohru("settings", "open");
  await s.until("settings window", async () => (await s.say("tohru-settings", "get settings_open")).code === 0, 15_000);
  await s.say("tohru-settings", `emit settings_category ${category}`);
  await sleep(2500);
}

const closeSettings = (s: Session) => s.tohru("settings", "close");

async function palette(s: Session, name: string, panelName: string) {
  await s.tohru("config", "set", "appearance.palette", name);
  await sleep(1800);
  await panel(s, panelName);
}

const mocha = (s: Session) => s.tohru("config", "set", "appearance.palette", "mocha").then(() => sleep(1500));

async function dragon(s: Session, ...steps: (string | number)[]) {
  if (!s.procs.alive("dragon-review")) {
    const stage = join(s.scratch, "dragon");
    if (!existsSync(stage)) {
      mkdirSync(stage);
      for (const item of readdirSync(s.shell))
        if (item !== "bar.plm" && item !== "bar.luau") symlinkSync(join(s.shell, item), join(stage, item));
      const events = ["review_listen", "review_think", "review_speak", "review_sentence", "review_calm", "review_pause",
                      "review_interrupt", "review_reduced", "review_key", "review_live", "review_finish"];
      const scene = readFileSync(join(s.shell, "bar.plm"), "utf8").replace("scene Tohru {", "scene DragonReview {")
        .replace(' include "panel-ink.plm"', events.map((e) => ` event ${e} ->`).join("\n") + '\n text review_pose = ""\n include "panel-ink.plm"');
      writeFileSync(join(stage, "review.plm"), scene);
      writeFileSync(join(stage, "review.luau"),
        readFileSync(join(ROOT, "tools/dragon/review.luau"), "utf8").replace("@ART@", join(s.shell, "assistant/dragon")));
    }
    s.procs.start("dragon-review", [s.runtime, "--scene", join(stage, "review.plm"), "--answer-as", "dragon-review", "--no-hud", "--stall", "0"],
                  { ...s.env, TOHRU_SHELL: "1" });
    await s.until("dragon review scene", async () => (await s.say("dragon-review", "get review_pose")).code === 0, 30_000);
    await sleep(4000);
  }
  for (const step of steps) {
    if (typeof step === "number") await sleep(step);
    else await s.say("dragon-review", ...step.split(" | "));
  }
}

const stopDragon = (s: Session) => s.procs.stop("dragon-review");

async function polkit(s: Session) {
  const dir = join(s.scratch, "pk");
  mkdirSync(dir, { recursive: true });
  s.procs.start("polkit-stand-in", ["python3", join(ROOT, "tests/polkit/stand-in.py"), dir], s.env);
  await s.until("polkit stand-in", async () => existsSync(join(dir, "env")) && existsSync(join(dir, "control")));
  const env = { ...s.env };
  for (const line of readFileSync(join(dir, "env"), "utf8").split("\n")) {
    const at = line.indexOf("=");
    if (at > 0) env[line.slice(0, at).replace(/^export /, "")] = line.slice(at + 1).replace(/^["']|["']$/g, "");
  }
  await s.tohru("config", "set", "polkit.agent", "true");
  s.procs.start("polkit", [join(s.pkg, "bin/tohru-polkit-run")], env);
  await sleep(4000);
  await control(join(dir, "control"), "begin component-shots 0 65534");
  await sleep(2500);
}

function control(path: string, line: string) {
  return new Promise<void>((done, fail) => {
    const conn = socket(path, () => conn.end(line + "\n"));
    conn.on("close", () => done());
    conn.on("error", fail);
    conn.setTimeout(3000, () => conn.destroy());
  });
}

async function stopPolkit(s: Session) {
  await s.procs.stop("polkit");
  await s.procs.stop("polkit-stand-in");
  await s.tohru("config", "set", "polkit.agent", "false");
}

const LOCK_STYLES = ["still-glass", "ribbon-key", "flooded-monolith", "drifting-frost-veil", "unfolding-glass-capsule",
  "edge-glass-drawer", "horizon-meniscus", "refractive-typographic-lens", "corner-anchor", "bar-drop-curtain"];

function lock(style: string): Component {
  const plain = style === "plain";
  return {
    name: `lock-${style}`, group: "Lock screen", crop: "full",
    description: plain ? "The plain lock, used when a styled lock scene fails to load." : `The “${style.replaceAll("-", " ")}” lock style.`,
    run: async () => {},
    capture: (s, file) => s.isolated(`lock-${style}`, "session", async (env, procs) => {
      procs.start("lock", [s.runtime, "--scene", join(s.shell, "lock", plain ? "plain.plm" : "lock.plm"), "--no-hud", "--stall", "0", "--answer-as", "tohru-lock"],
        { ...env, TOHRU_SHELL: "1", TOHRU_LOCKER: "1", TOHRU_LOCK_STYLE: plain ? "" : style, USER: "mira", HOSTNAME: "harbour-desk" });
      await sleep(5000);
      if (!procs.alive("lock")) throw new Error("the lock scene exited");
      await s.grab(env, file);
    }),
  };
}

const greeter: Component = {
  name: "greeter", group: "Lock screen", crop: "full",
  description: "The login greeter on sway, as greetd runs it. It lists this machine's real accounts and hostname, which the tool cannot fake.",
  run: async () => {},
  capture: (s, file) => s.isolated("greeter", "sway", async (env, procs, root) => {
    mkdirSync(join(root, "share/wayland-sessions"), { recursive: true });
    mkdirSync(join(root, "greeter-state"), { recursive: true });
    writeFileSync(join(root, "share/wayland-sessions/hyprland.desktop"), "[Desktop Entry]\nName=Hyprland\nExec=/bin/true\nDesktopNames=Hyprland\n");
    writeFileSync(join(root, "greeter.toml"), '[greeter]\nstyle = "flooded-monolith"\ndefault_user = "mira"\ndefault_session = "hyprland"\n');
    const sock = join(root, "greetd.sock");
    const server = s.greetd(sock);
    try {
      procs.start("greeter", [join(s.pkg, "bin/tohru-greeter")], {
        ...env, HOME: "/var/empty", HOSTNAME: "harbour-desk", PLEAMAR_NO_PORTAL: "1", GREETD_SOCK: sock,
        TOHRU_MANAGED_CONFIG: join(root, "greeter.toml"), TOHRU_GREETER_SESSIONS_DIRS: join(root, "share"),
        TOHRU_GREETER_STATE_DIR: join(root, "greeter-state"),
      });
      await sleep(6000);
      if (!procs.alive("greeter")) throw new Error("the greeter exited");
      await s.grab(env, file);
    } finally {
      server.close();
    }
  }),
};

const C = (name: string, group: string, description: string, run: Component["run"], extra: Partial<Component> = {}): Component =>
  ({ name, group, description, run, ...extra });

export const COMPONENTS: Component[] = [
  C("desktop", "Desktop", "The whole desktop: bar, rounded screen corners and wallpaper.", async () => {}, { crop: "full" }),
  C("bar", "Desktop", "The top bar: workspaces, clock, tray, status icons and the assistant button.", async () => {}, { crop: BAR }),
  C("bar-assistant-ready", "Desktop", "The unread mark on the assistant button after an alert.", async (s) => {
    const result = await s.tohru("assistant", "alert", "--chat", s.chatId(SOURDOUGH), "--title", "Tohru", "Your starter is ready.");
    if (result.code !== 0) throw new Error(result.stderr);
    await s.until("unread assistant mark", async () =>
      (await s.say("tohru", "get ai_ready")).stdout.trim() === "true");
    // Give the bar a frame to paint the mark after the controller acknowledges it.
    await sleep(800);
  }, { crop: { x: 1460, y: 0, w: 175, h: 44 }, after: clearNotifications }),
  C("screen-corner", "Desktop", "A rounded screen corner drawn over the wallpaper.", async () => {}, { crop: { x: 0, y: 920, w: 240, h: 160 } }),

  C("panel-sound", "Panels", "Sound: output volume, devices and per-app streams.", (s) => panel(s, "sound")),
  C("panel-sound-unfolded", "Panels", "Sound, unfolded to every output and input device.", (s) => panel(s, "sound", "sound_fold_toggle")),
  C("panel-calendar", "Panels", "Calendar: the month at a glance.", (s) => panel(s, "calendar")),
  C("panel-calendar-day", "Panels", "Calendar with a day picked.", (s) => panel(s, "calendar", "calendar_day 18")),
  C("panel-network", "Panels", "Network: the active connection and its signal.", (s) => panel(s, "network")),
  C("panel-network-wifi", "Panels", "Network, listing nearby Wi-Fi networks.", (s) => panel(s, "network", "network_open_view 0")),
  C("panel-network-ethernet", "Panels", "Network, on the wired connections view.", (s) => panel(s, "network", "network_open_view 0", "network_view 1")),
  C("panel-media", "Panels", "Media: the current player with artwork and controls.", (s) => panel(s, "media")),
  C("panel-media-unfolded", "Panels", "Media, unfolded with the timeline and player list.", (s) => panel(s, "media", "media_fold_toggle")),
  C("panel-bluetooth", "Panels", "Bluetooth: connected devices and their batteries.", (s) => panel(s, "bluetooth")),
  C("panel-bluetooth-unfolded", "Panels", "Bluetooth, unfolded to paired and nearby devices.", (s) => panel(s, "bluetooth", "bluetooth_fold_toggle")),
  C("panel-wallpaper", "Panels", "Wallpaper: the current wallpaper and quick picks.", (s) => panel(s, "wallpaper")),
  C("panel-wallpaper-library", "Panels", "Wallpaper, unfolded to the whole library.", (s) => panel(s, "wallpaper", "wall_fold_toggle")),
  C("panel-about", "Panels", "About in the sandbox. System identity, startup disk and configuration are unavailable.", (s) => panel(s, "about")),
  C("panel-info", "Panels", "System information with partial hardware and OS data from the sandbox.", (s) => panel(s, "info", "info_unfold")),
  C("panel-info-displays", "Panels", "Displays with no outputs reported by the sandbox.", (s) => panel(s, "info", "info_unfold", "info_page 1")),
  C("panel-info-storage", "Panels", "Storage devices reported by the sandbox, with partial device metadata.", (s) => panel(s, "info", "info_unfold", "info_page 4")),
  C("panel-info-platform", "Panels", "Platform in the sandbox, with kernel information and no OS version.", (s) => panel(s, "info", "info_unfold", "info_page 5")),
  C("panel-info-power", "Panels", "Power with no battery reported by the sandbox.", (s) => panel(s, "info", "info_unfold", "info_page 6")),
  C("panel-tray", "Panels", "The tray panel with every status icon.", (s) => panel(s, "tray")),
  C("tray-menu", "Panels", "A tray app's menu.", (s) => s.say("tohru", "emit tray_menu_open 0").then(() => sleep(2000))),

  C("osd-volume", "OSD", "Volume OSD.", (s) => osd(s, ["fact osd_input false", "fact osd_muted false", "fact osd_level 0.58", "text osd_label 58",
    "text osd_device Desk Speakers", "fact osd_known true"])),
  C("osd-muted", "OSD", "Volume OSD, muted.", (s) => osd(s, ["fact osd_input false", "fact osd_muted true", "fact osd_level 0.58", "text osd_label 58",
    "text osd_device Desk Speakers", "fact osd_known true"])),
  C("osd-microphone", "OSD", "Microphone OSD.", (s) => osd(s, ["fact osd_input true", "fact osd_muted false", "fact osd_level 0.72", "text osd_label 72",
    "text osd_device Studio Microphone", "fact osd_known true"])),

  C("toasts", "Notifications", "Notification toasts stacked under the bar.", toasts, { after: clearNotifications }),
  C("toast-critical", "Notifications", "A critical toast, which stays until dismissed.",
    (s) => s.notify("Battery Monitor", "Controller battery low", "Pebble Controller is at 8%. Connect it to charge soon.", 2, "battery-caution").then(() => sleep(1500)),
    { after: clearNotifications }),
  C("notification-centre", "Notifications", "The notification centre with recent notifications.",
    (s) => filledCentre(s).then(() => s.tohru("notifications", "open")).then(() => sleep(2000)), { after: clearNotifications }),
  C("notification-centre-dnd", "Notifications", "The notification centre with Do Not Disturb on.",
    (s) => filledCentre(s).then(() => s.tohru("notifications", "dnd", "on")).then(() => s.tohru("notifications", "open")).then(() => sleep(2000)),
    { after: (s) => s.tohru("notifications", "dnd", "off").then(() => clearNotifications(s)) }),

  C("assistant-empty", "Assistant", "The assistant popup on a new chat.",
    (s) => s.tohru("assistant", "open").then(() => s.say("tohru", "emit assistant_new")).then(() => sleep(2500))),
  C("assistant-chat", "Assistant", "The assistant mid-conversation, with formatted replies.", (s) => chat(s)),
  C("assistant-history", "Assistant", "The assistant's chat history.",
    (s) => chat(s).then(() => s.say("tohru", "emit assistant_history")).then(() => sleep(2000))),
  C("assistant-alert", "Assistant", "An assistant alert dropping from the bar.",
    (s) => s.tohru("assistant", "alert", "--title", "Tohru", "Your sourdough starter should be ready to feed again.").then(() => sleep(1800))),
  C("assistant-signed-out", "Assistant", "The assistant with a provider that is not signed in.",
    (s) => s.tohru("assistant", "open").then(() => sleep(1200)).then(() => s.say("tohru", "emit assistant_choose 3")).then(() => sleep(2000)),
    { after: (s) => s.say("tohru", "emit assistant_choose 0") }),
  C("assistant-voice-error", "Assistant", "The assistant explaining why voice is unavailable.",
    (s) => s.tohru("assistant", "open").then(() => s.say("tohru", "emit assistant_new")).then(() => sleep(1000))
      .then(() => s.say("tohru", "fact ai_voice_failed true", "text ai_voice_error Voice is unavailable: the kokoro speech model is not installed. Run tohru doctor for details."))
      .then(() => sleep(1200))),

  C("dragon-idle", "Assistant dragon", "The dragon resting by the bar.", (s) => dragon(s, "emit review_live", 1500), { crop: DRAGON }),
  C("dragon-listening", "Assistant dragon", "The dragon listening, with the live transcript.",
    (s) => dragon(s, "emit review_listen | text ai_transcript What should I cook for dinner tonight?", 2500), { crop: DRAGON }),
  C("dragon-thinking", "Assistant dragon", "The dragon thinking.", (s) => dragon(s, "text ai_transcript  | emit review_think", 3000), { crop: DRAGON }),
  C("dragon-speaking", "Assistant dragon", "The dragon speaking, lip-synced to the reply.",
    (s) => dragon(s, "emit review_speak | text ai_draft That is wonderful! A mushroom risotto would be perfect tonight. | emit review_sentence | text ai_transcript A mushroom risotto would be perfect tonight.", 1200),
    { crop: DRAGON }),
  C("dragon-paused", "Assistant dragon", "The dragon paused mid-reply.", (s) => dragon(s, "emit review_pause | text ai_transcript ", 1500), { crop: DRAGON }),
  C("dragon-reduced-motion", "Assistant dragon", "The dragon with reduced motion.",
    (s) => dragon(s, "emit review_calm | emit review_reduced 1", 2500), { crop: DRAGON, after: (s) => s.say("dragon-review", "emit review_reduced 0") }),
  ...[0, 5, 10, 15].map((key) => C(`dragon-pose-${key}`, "Assistant dragon", `Dragon pose ${key} from the animation atlas.`,
    (s) => dragon(s, `emit review_key ${key}`, 500), { crop: DRAGON, after: key === 15 ? stopDragon : undefined })),

  C("launcher", "Launcher", "The app launcher on its home view.", (s) => s.tohru("launcher", "open").then(() => sleep(2500))),
  C("launcher-category", "Launcher", "The launcher on a category tab.",
    (s) => s.tohru("launcher", "open").then(() => sleep(1500)).then(() => s.say("tohru-launcher", "emit launcher_tab 2")).then(() => sleep(1500))),
  C("launcher-search", "Launcher", "The launcher filtering apps as you type.",
    (s) => s.tohru("launcher", "open").then(() => sleep(1500)).then(() => s.say("tohru-launcher", "text launcher_query blen")).then(() => sleep(1500)),
    { after: (s) => s.say("tohru-launcher", "text launcher_query ") }),

  ...["bar", "appearance", "system", "shortcuts", "assistant"].map((page, i) =>
    C(`settings-${page}`, "Settings", page === "appearance" ? "Appearance settings. The always-visible corner size field overlaps the rows below it." : `Settings: the ${page} page.`, (s) => settings(s, i + 1), { after: closeSettings })),

  C("session-menu", "Session", "The session menu: lock, log out, suspend, restart and shut down (never pressed here).",
    (s) => s.tohru("session", "open").then(() => sleep(2500))),
  C("polkit-dialog", "Session", "The authentication dialog the polkit agent shows for admin actions.", polkit, { after: stopPolkit }),

  ...LOCK_STYLES.map(lock), lock("plain"), greeter,

  ...[["rose_pine", "sound"], ["nord", "calendar"], ["gruvbox", "media"], ["tokyo_night", "bluetooth"]].map(([name, panelName]) =>
    C(`palette-${name.replace("_", "-")}`, "Palettes", `The ${name.replace("_", " ")} palette on the ${panelName} panel.`,
      (s) => palette(s, name, panelName), { after: mocha })),

  ...([["sound", []], ["calendar", []], ["network", ["network_open_view 0"]], ["media", []], ["bluetooth", ["bluetooth_fold_toggle"]],
       ["wallpaper", []], ["info", ["info_unfold"]], ["tray", []]] as [string, string[]][]).map(([name, events]) =>
    C(`light-panel-${name}`, "Light glass", name === "info" ? "System information in light glass with partial sandbox data." : `The ${name} panel over a bright wallpaper, in light glass.`, (s) => panel(s, name, ...events), { phase: "light" })),
  C("light-desktop", "Light glass", "The desktop over a bright wallpaper.", async () => {}, { phase: "light", crop: "full" }),
  C("light-toasts", "Light glass", "Toasts in light glass.", toasts, { phase: "light", after: clearNotifications }),
  C("light-notification-centre", "Light glass", "The notification centre in light glass.",
    (s) => filledCentre(s).then(() => s.tohru("notifications", "open")).then(() => sleep(2000)), { phase: "light", after: clearNotifications }),
  C("light-assistant-chat", "Light glass", "The assistant in light glass.", (s) => chat(s), { phase: "light" }),
  C("light-launcher", "Light glass", "The launcher in light glass.", (s) => s.tohru("launcher", "open").then(() => sleep(2500)), { phase: "light" }),
  C("light-session-menu", "Light glass", "The session menu in light glass.", (s) => s.tohru("session", "open").then(() => sleep(2500)), { phase: "light" }),
  C("light-tray-menu", "Light glass", "A tray menu in light glass.", (s) => s.say("tohru", "emit tray_menu_open 1").then(() => sleep(2000)), { phase: "light" }),
];
