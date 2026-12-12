import { connect as socket } from "node:net";
import { existsSync, mkdirSync, readFileSync, rmSync, readdirSync, symlinkSync, writeFileSync } from "node:fs";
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
  // Components sharing a chain run in one session, in order; `audio` ones share the session that plays sound streams.
  chain?: string;
  audio?: boolean;
  cost?: number;
  // Areas that keep animating, left out when waiting for the screen to settle, and a looser channel tolerance.
  ignore?: Box[];
  channel?: number;
  run(s: Session): Promise<unknown>;
  capture?(s: Session, file: string): Promise<unknown>;
  after?(s: Session): Promise<unknown>;
};

const ROOT = resolve(import.meta.dirname, "../..");

const BAR = { x: 0, y: 0, w: 1920, h: 44 };
const DRAGON = { x: 1480, y: 760, w: 440, h: 320 };
const SOURDOUGH = "Sourdough starter schedule";

// Water and other loops that never stop, by where they sit on a 1920x1080 screen.
const WATER = {
  sound: { x: 1430, y: 32, w: 350, h: 210 },
  bluetooth: { x: 1430, y: 84, w: 290, h: 156 },
  media: { x: 1200, y: 34, w: 260, h: 176 },
  wallpaper: { x: 1404, y: 118, w: 292, h: 118 },
  osd: { x: 1828, y: 474, w: 84, h: 200 },
  session: { x: 28, y: 94, w: 266, h: 152 },
  polkit: { x: 776, y: 560, w: 390, h: 60 },
  monolith: { x: 788, y: 584, w: 344, h: 150 },
  meniscus: { x: 0, y: 650, w: 1920, h: 430 },
};
// The launcher's search field blinks its caret.
const CARET = { x: 776, y: 386, w: 64, h: 54 };
const water = (name: string) => name in WATER ? { ignore: [WATER[name as keyof typeof WATER]] } : {};
// Toasts keep shifting by a dozen levels while they are shown.
const TOASTS = { channel: 18 };
// The notification centre's glass fill keeps moving by up to 29 levels (its cards, under 10).
const CENTRE = { channel: 32 };

// A month-grid cell (Sunday-first, starting at the week of the 1st) that is not today's: picking today draws nothing new.
export function pickedCell(now = new Date()) {
  const today = new Date(now.getFullYear(), now.getMonth(), 1).getDay() + now.getDate() - 1;
  return today === 18 ? 19 : 18;
}

async function panel(s: Session, name: string, ...events: string[]) {
  await s.step(`open ${name}`, () => s.tohru("panel", "open", name));
  for (const event of events) await s.step(event, () => s.say("tohru", `emit ${event}`));
}

const say = (s: Session, ...requests: string[]) => s.step(requests.join(", ").slice(0, 60), () => s.say("tohru", ...requests));
const tohru = (s: Session, ...argv: string[]) => s.step(argv.join(" ").slice(0, 60), () => s.tohru(...argv));

// A toast's countdown bar runs until it expires about eight seconds later, so the stack never stands still:
// these shots keep the fixed timing that staggers the three toasts.
async function toasts(s: Session, gap = 400, last = 1500) {
  await s.notify("Calendar", "Design review in 15 minutes", "Studio B · with the motion team", 1, "x-office-calendar");
  await sleep(gap);
  await s.notify("Thunderbird", "Mira Okafor", "Sent you the harbour photos — the lantern shots came out great.", 1, "thunderbird");
  await sleep(gap);
  await s.notify("Syncthing", "Sync complete", "Folder “Sketchbook” is up to date on all 3 devices.", 0, "syncthing");
  await sleep(last);
}

// The centre opens on the bare desktop once every toast has expired.
async function filledCentre(s: Session, dnd = false) {
  await s.step("toasts expire", async () => {
    await toasts(s, 0, 0);
    await s.notify("Steam", "Download complete", "Moonlit Isles is ready to play.", 1, "steam");
  }, { timeout: 25_000 });
  if (dnd) await tohru(s, "notifications", "dnd", "on");
  await tohru(s, "notifications", "open");
}

const clearNotifications = (s: Session) => s.tohru("notifications", "clear");

const chat = (s: Session, title = SOURDOUGH) => tohru(s, "assistant", "show", s.chatId(title));

const osd = (s: Session, facts: string[]) => say(s, ...facts, "fact osd_open true");

async function settings(s: Session, category: number) {
  await s.step(`settings ${category}`, async () => {
    await s.tohru("settings", "open");
    await s.until("settings window", async () => (await s.say("tohru-settings", "get settings_open")).code === 0, 15_000);
    await s.say("tohru-settings", `emit settings_category ${category}`);
  });
}

const closeSettings = (s: Session) => s.tohru("settings", "close");

async function palette(s: Session, name: string, panelName: string) {
  await tohru(s, "config", "set", "appearance.palette", name);
  await panel(s, panelName);
}

const mocha = (s: Session) => tohru(s, "config", "set", "appearance.palette", "mocha");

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
  rmSync(dir, { recursive: true, force: true });
  mkdirSync(dir, { recursive: true });
  s.procs.start("polkit-stand-in", ["python3", join(ROOT, "tests/polkit/stand-in.py"), dir], s.env);
  await s.until("polkit stand-in", async () => existsSync(join(dir, "env")) && existsSync(join(dir, "control")));
  const env = { ...s.env };
  for (const line of readFileSync(join(dir, "env"), "utf8").split("\n")) {
    const at = line.indexOf("=");
    if (at > 0) env[line.slice(0, at).replace(/^export /, "")] = line.slice(at + 1).replace(/^["']|["']$/g, "");
  }
  await s.tohru("config", "set", "polkit.agent", "true");
  // On sway the agent learns no focused monitor, so the card would have no output to open on.
  if (!s.env.HYPRLAND_INSTANCE_SIGNATURE) await s.tohru("config", "set", "bar.preferred_output", s.env.TCS_OUTPUT!);
  s.procs.start("polkit", [join(s.pkg, "bin/tohru-polkit-run")], env);
  // The stand-in refuses to begin until the agent has registered with it.
  // The agent starts its dialog scene on the first request, which can take several seconds.
  await s.step("polkit dialog", () => s.until("the polkit agent", async () =>
    (await control(join(dir, "control"), "begin component-shots 0 65534").catch(() => "")).trim() === "ok", 20_000, 200), { change: 12_000 });
}

function control(path: string, line: string) {
  return new Promise<string>((done, fail) => {
    let reply = "";
    const conn = socket(path, () => conn.write(line + "\n"));
    conn.on("data", (data) => reply += data);
    conn.on("close", () => done(reply));
    conn.on("error", fail);
    conn.setTimeout(6000, () => conn.destroy());
  });
}

async function stopPolkit(s: Session) {
  await s.procs.stop("polkit");
  await s.procs.stop("polkit-stand-in");
  await s.tohru("config", "set", "polkit.agent", "false");
  if (!s.env.HYPRLAND_INSTANCE_SIGNATURE) await s.tohru("config", "set", "bar.preferred_output", "");
}

const LOCK_STYLES = ["still-glass", "ribbon-key", "flooded-monolith", "drifting-frost-veil", "unfolding-glass-capsule",
  "edge-glass-drawer", "horizon-meniscus", "refractive-typographic-lens", "corner-anchor", "bar-drop-curtain"];

function lock(style: string): Component {
  const plain = style === "plain";
  return {
    name: `lock-${style}`, group: "Lock screen", crop: "full", cost: 2,
    ...water(style === "flooded-monolith" ? "monolith" : style === "horizon-meniscus" ? "meniscus" : ""),
    description: plain ? "The plain lock, used when a styled lock scene fails to load." : `The “${style.replaceAll("-", " ")}” lock style.`,
    run: async () => {},
    capture: (s, file) => s.isolated(`lock-${style}`, "session", async (env, procs, _root, from) => {
      procs.start("lock", [s.runtime, "--scene", join(s.shell, "lock", plain ? "plain.plm" : "lock.plm"), "--no-hud", "--stall", "0", "--answer-as", "tohru-lock"],
        { ...env, TOHRU_SHELL: "1", TOHRU_LOCKER: "1", TOHRU_LOCK_STYLE: plain ? "" : style, USER: "mira", HOSTNAME: "harbour-desk" });
      await s.settle(`lock ${style}`, { env, from, change: 10_000, min: 300 });
      if (!procs.alive("lock")) throw new Error("the lock scene exited");
      await s.grab(env, file);
    }),
  };
}

const greeter: Component = {
  name: "greeter", group: "Lock screen", crop: "full", cost: 2, ...water("monolith"),
  description: "The login greeter on sway, as greetd runs it. It lists this machine's real accounts and hostname, which the tool cannot fake.",
  run: async () => {},
  capture: (s, file) => s.isolated("greeter", "sway", async (env, procs, root, from) => {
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
      await s.settle("greeter", { env, from, change: 10_000, min: 300 });
      if (!procs.alive("greeter")) throw new Error("the greeter exited");
      await s.grab(env, file);
    } finally {
      server.close();
    }
  }),
};

// The dragon keeps moving, so its shots wait fixed times for the pose each one shows.
const DRAGON_SHOT = { crop: DRAGON, chain: "dragon", ignore: [DRAGON] };
const LIGHT = { phase: "light", chain: "light" } as const;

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
    await s.settle("unread mark", { box: { x: 1460, y: 0, w: 175, h: 44 }, min: 100 });
  }, { crop: { x: 1460, y: 0, w: 175, h: 44 }, after: clearNotifications }),
  C("screen-corner", "Desktop", "A rounded screen corner drawn over the wallpaper.", async () => {}, { crop: { x: 0, y: 920, w: 240, h: 160 } }),

  C("panel-sound", "Panels", "Sound: output volume, devices and per-app streams.", (s) => panel(s, "sound"), { audio: true, ...water("sound") }),
  // The folded panel's water would hide the whole unfold, and the unfolded panel has none, so only opening ignores it.
  C("panel-sound-unfolded", "Panels", "Sound, unfolded to every output and input device.", async (s) => {
    await s.step("open sound", () => s.tohru("panel", "open", "sound"), water("sound"));
    await s.step("sound_fold_toggle", () => s.say("tohru", "emit sound_fold_toggle"), { ignore: [] });
  },
    // Without audio the unfolded panel is a slim, dark "Waiting for audio" strip against the dark top of the wallpaper.
    { audio: true, minChanged: 800 }),
  C("panel-calendar", "Panels", "Calendar: the month at a glance.", (s) => panel(s, "calendar")),
  C("panel-calendar-day", "Panels", "Calendar with a day picked.", (s) => panel(s, "calendar", `calendar_day ${pickedCell()}`)),
  C("panel-network", "Panels", "Network: the active connection and its signal.", (s) => panel(s, "network")),
  C("panel-network-wifi", "Panels", "Network, listing nearby Wi-Fi networks.", (s) => panel(s, "network", "network_open_view 0")),
  C("panel-network-ethernet", "Panels", "Network, on the wired connections view.", (s) => panel(s, "network", "network_open_view 0", "network_view 1")),
  C("panel-media", "Panels", "Media: the current player with artwork and controls.", (s) => panel(s, "media"), water("media")),
  C("panel-media-unfolded", "Panels", "Media, unfolded with the timeline and player list.", (s) => panel(s, "media", "media_fold_toggle"), water("media")),
  C("panel-bluetooth", "Panels", "Bluetooth: connected devices and their batteries.", (s) => panel(s, "bluetooth"), water("bluetooth")),
  C("panel-bluetooth-unfolded", "Panels", "Bluetooth, unfolded to paired and nearby devices.", (s) => panel(s, "bluetooth", "bluetooth_fold_toggle"), water("bluetooth")),
  C("panel-wallpaper", "Panels", "Wallpaper: the current wallpaper and quick picks.", (s) => panel(s, "wallpaper"), water("wallpaper")),
  C("panel-wallpaper-library", "Panels", "Wallpaper, unfolded to the whole library.", (s) => panel(s, "wallpaper", "wall_fold_toggle"), water("wallpaper")),
  C("panel-about", "Panels", "About in the sandbox. System identity, startup disk and configuration are unavailable.", (s) => panel(s, "about")),
  C("panel-info", "Panels", "System information with partial hardware and OS data from the sandbox.", (s) => panel(s, "info", "info_unfold")),
  C("panel-info-displays", "Panels", "Displays with no outputs reported by the sandbox.", (s) => panel(s, "info", "info_unfold", "info_page 1")),
  C("panel-info-storage", "Panels", "Storage devices reported by the sandbox, with partial device metadata.", (s) => panel(s, "info", "info_unfold", "info_page 4")),
  C("panel-info-platform", "Panels", "Platform in the sandbox, with kernel information and no OS version.", (s) => panel(s, "info", "info_unfold", "info_page 5")),
  C("panel-info-power", "Panels", "Power with no battery reported by the sandbox.", (s) => panel(s, "info", "info_unfold", "info_page 6")),
  C("panel-tray", "Panels", "The tray panel with every status icon.", (s) => panel(s, "tray")),
  C("tray-menu", "Panels", "A tray app's menu.", (s) => say(s, "emit tray_menu_open 0")),

  C("osd-volume", "OSD", "Volume OSD.", (s) => osd(s, ["fact osd_input false", "fact osd_muted false", "fact osd_level 0.58", "text osd_label 58",
    "text osd_device Desk Speakers", "fact osd_known true"]), water("osd")),
  C("osd-muted", "OSD", "Volume OSD, muted.", (s) => osd(s, ["fact osd_input false", "fact osd_muted true", "fact osd_level 0.58", "text osd_label 58",
    "text osd_device Desk Speakers", "fact osd_known true"]), water("osd")),
  C("osd-microphone", "OSD", "Microphone OSD.", (s) => osd(s, ["fact osd_input true", "fact osd_muted false", "fact osd_level 0.72", "text osd_label 72",
    "text osd_device Studio Microphone", "fact osd_known true"]), water("osd")),

  C("toasts", "Notifications", "Notification toasts stacked under the bar.", (s) => toasts(s), { after: clearNotifications, ...TOASTS }),
  C("toast-critical", "Notifications", "A critical toast, which stays until dismissed.",
    (s) => s.step("toast", () => s.notify("Battery Monitor", "Controller battery low", "Pebble Controller is at 8%. Connect it to charge soon.", 2, "battery-caution")),
    { after: clearNotifications, ...TOASTS }),
  C("notification-centre", "Notifications", "The notification centre with recent notifications.",
    (s) => filledCentre(s), { after: clearNotifications, ...CENTRE }),
  C("notification-centre-dnd", "Notifications", "The notification centre with Do Not Disturb on.",
    (s) => filledCentre(s, true),
    { after: (s) => s.tohru("notifications", "dnd", "off").then(() => clearNotifications(s)), ...CENTRE }),

  C("assistant-empty", "Assistant", "The assistant popup on a new chat.",
    (s) => s.step("new chat", () => s.tohru("assistant", "open").then(() => s.say("tohru", "emit assistant_new")))),
  C("assistant-chat", "Assistant", "The assistant mid-conversation, with formatted replies.", (s) => chat(s)),
  C("assistant-history", "Assistant", "The assistant's chat history.",
    (s) => chat(s).then(() => say(s, "emit assistant_history"))),
  C("assistant-alert", "Assistant", "An assistant alert dropping from the bar.",
    // The alert leaves on its own a few seconds later, so the shot keeps a fixed delay.
    (s) => s.tohru("assistant", "alert", "--title", "Tohru", "Your sourdough starter should be ready to feed again.").then(() => sleep(1800))),
  C("assistant-signed-out", "Assistant", "The assistant with a provider that is not signed in.",
    (s) => tohru(s, "assistant", "open").then(() => say(s, "emit assistant_choose 3")),
    { after: (s) => s.say("tohru", "emit assistant_choose 0") }),
  C("assistant-voice-error", "Assistant", "The assistant explaining why voice is unavailable.",
    (s) => s.step("new chat", () => s.tohru("assistant", "open").then(() => s.say("tohru", "emit assistant_new")))
      .then(() => say(s, "fact ai_voice_failed true", "text ai_voice_error Voice is unavailable: the kokoro speech model is not installed. Run tohru doctor for details."))),

  C("dragon-idle", "Assistant dragon", "The dragon resting by the bar.", (s) => dragon(s, "emit review_live", 1500), { ...DRAGON_SHOT }),
  C("dragon-listening", "Assistant dragon", "The dragon listening, with the live transcript.",
    (s) => dragon(s, "emit review_listen | text ai_transcript What should I cook for dinner tonight?", 2500), { ...DRAGON_SHOT }),
  C("dragon-thinking", "Assistant dragon", "The dragon thinking.", (s) => dragon(s, "text ai_transcript  | emit review_think", 3000), { ...DRAGON_SHOT }),
  C("dragon-speaking", "Assistant dragon", "The dragon speaking, lip-synced to the reply.",
    (s) => dragon(s, "emit review_speak | text ai_draft That is wonderful! A mushroom risotto would be perfect tonight. | emit review_sentence | text ai_transcript A mushroom risotto would be perfect tonight.", 1200),
    { ...DRAGON_SHOT }),
  C("dragon-paused", "Assistant dragon", "The dragon paused mid-reply.", (s) => dragon(s, "emit review_pause | text ai_transcript ", 1500), { ...DRAGON_SHOT }),
  C("dragon-reduced-motion", "Assistant dragon", "The dragon with reduced motion.",
    (s) => dragon(s, "emit review_calm | emit review_reduced 1", 2500), { ...DRAGON_SHOT, after: (s) => s.say("dragon-review", "emit review_reduced 0") }),
  ...[0, 5, 10, 15].map((key) => C(`dragon-pose-${key}`, "Assistant dragon", `Dragon pose ${key} from the animation atlas.`,
    (s) => dragon(s, `emit review_key ${key}`, 500), { ...DRAGON_SHOT, after: key === 15 ? stopDragon : undefined })),

  C("launcher", "Launcher", "The app launcher on its home view.", (s) => tohru(s, "launcher", "open")),
  C("launcher-category", "Launcher", "The launcher on a category tab.",
    (s) => tohru(s, "launcher", "open").then(() => s.step("tab", () => s.say("tohru-launcher", "emit launcher_tab 2")))),
  C("launcher-search", "Launcher", "The launcher filtering apps as you type.",
    (s) => tohru(s, "launcher", "open").then(() => s.step("query", () => s.say("tohru-launcher", "text launcher_query blen"))),
    { after: (s) => s.say("tohru-launcher", "text launcher_query "), ignore: [CARET] }),

  ...["bar", "appearance", "system", "shortcuts", "assistant"].map((page, i) =>
    C(`settings-${page}`, "Settings", page === "appearance" ? "Appearance settings. The always-visible corner size field overlaps the rows below it." : `Settings: the ${page} page.`, (s) => settings(s, i + 1), { after: closeSettings })),

  C("session-menu", "Session", "The session menu: lock, log out, suspend, restart and shut down (never pressed here).",
    (s) => tohru(s, "session", "open"), water("session")),
  C("polkit-dialog", "Session", "The authentication dialog the polkit agent shows for admin actions.", polkit, { after: stopPolkit, ...water("polkit") }),

  ...LOCK_STYLES.map(lock), lock("plain"), greeter,

  ...[["rose_pine", "sound"], ["nord", "calendar"], ["gruvbox", "media"], ["tokyo_night", "bluetooth"]].map(([name, panelName]) =>
    C(`palette-${name.replace("_", "-")}`, "Palettes", `The ${name.replace("_", " ")} palette on the ${panelName} panel.`,
      (s) => palette(s, name, panelName), { after: mocha, audio: panelName === "sound", ...water(panelName) })),

  ...([["sound", []], ["calendar", []], ["network", ["network_open_view 0"]], ["media", []], ["bluetooth", ["bluetooth_fold_toggle"]],
       ["wallpaper", []], ["info", ["info_unfold"]], ["tray", []]] as [string, string[]][]).map(([name, events]) =>
    C(`light-panel-${name}`, "Light glass", name === "info" ? "System information in light glass with partial sandbox data." : `The ${name} panel over a bright wallpaper, in light glass.`, (s) => panel(s, name, ...events), { ...LIGHT, audio: name === "sound", ...water(name) })),
  C("light-desktop", "Light glass", "The desktop over a bright wallpaper.", async () => {}, { ...LIGHT, crop: "full" }),
  C("light-toasts", "Light glass", "Toasts in light glass.", (s) => toasts(s), { ...LIGHT, after: clearNotifications, ...TOASTS }),
  C("light-notification-centre", "Light glass", "The notification centre in light glass.",
    (s) => filledCentre(s), { ...LIGHT, after: clearNotifications, ...CENTRE }),
  C("light-assistant-chat", "Light glass", "The assistant in light glass.", (s) => chat(s), { ...LIGHT }),
  C("light-launcher", "Light glass", "The launcher in light glass.", (s) => tohru(s, "launcher", "open"), { ...LIGHT }),
  C("light-session-menu", "Light glass", "The session menu in light glass.", (s) => tohru(s, "session", "open"), { ...LIGHT, ...water("session") }),
  C("light-tray-menu", "Light glass", "A tray menu in light glass.", (s) => say(s, "emit tray_menu_open 1"), { ...LIGHT }),
];
