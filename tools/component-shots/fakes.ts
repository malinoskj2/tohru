import dbus from "dbus-next";

dbus.setBigIntCompat(true);
const { Interface, ACCESS_READ } = dbus.interface;
const { Variant } = dbus;
type Bus = ReturnType<typeof dbus.sessionBus>;

type Prop = [signature: string, value: unknown | (() => unknown)];
type Method = [inSignature: string, outSignature: string, call: (...args: any[]) => unknown];
type Spec = { props?: Record<string, Prop>; methods?: Record<string, Method>; signals?: Record<string, string> };

function iface(name: string, spec: Spec) {
  class Fake extends Interface {}
  const properties: Record<string, object> = {};
  const methods: Record<string, object> = {};
  const signals: Record<string, object> = {};
  for (const [prop, [signature, value]] of Object.entries(spec.props ?? {})) {
    properties[prop] = { signature, access: ACCESS_READ };
    Object.defineProperty(Fake.prototype, prop, { get: () => (typeof value === "function" ? (value as () => unknown)() : value) });
  }
  for (const [method, [inSignature, outSignature, call]] of Object.entries(spec.methods ?? {})) {
    methods[method] = { inSignature, outSignature };
    (Fake.prototype as any)[method] = call;
  }
  for (const [signal, signature] of Object.entries(spec.signals ?? {})) {
    signals[signal] = { signature };
    (Fake.prototype as any)[signal] = (...args: unknown[]) => args;
  }
  Fake.configureMembers({ properties, methods, signals });
  return new Fake(name);
}

export function connect(address: string): Bus {
  return dbus.sessionBus({ busAddress: address });
}

const NM = "org.freedesktop.NetworkManager";
const P = "/org/freedesktop/NetworkManager";
const ACCESS_POINTS: [string, number, boolean][] = [
  ["Lighthouse", 92, true], ["Tidepool 5G", 78, true], ["Harbor Guest", 64, false], ["Kelp Forest", 51, true],
  ["Moonwake", 40, true], ["Driftwood Café", 28, false], ["Coral Reef", 17, true],
];
const SAVED = ["Lighthouse", "Tidepool 5G", "Moonwake"];

function networkManager(bus: Bus) {
  const aps = ACCESS_POINTS.map((_, i) => `${P}/AccessPoint/${i + 1}`);
  bus.export(P, iface(NM, {
    props: { State: ["u", 70], WirelessEnabled: ["b", true], NetworkingEnabled: ["b", true],
             PrimaryConnection: ["o", `${P}/ActiveConnection/1`], Version: ["s", "1.50.0"] },
    methods: { GetDevices: ["", "ao", () => [`${P}/Devices/1`, `${P}/Devices/2`]] },
  }));
  bus.export(`${P}/Devices/1`, iface(`${NM}.Device`, { props: { DeviceType: ["u", 2], Interface: ["s", "wlan0"] } }));
  bus.export(`${P}/Devices/1`, iface(`${NM}.Device.Wireless`, {
    props: { ActiveAccessPoint: ["o", aps[0]] },
    methods: { GetAllAccessPoints: ["", "ao", () => aps], GetAccessPoints: ["", "ao", () => aps], RequestScan: ["a{sv}", "", () => {}] },
  }));
  bus.export(`${P}/Devices/2`, iface(`${NM}.Device`, { props: { DeviceType: ["u", 1], Interface: ["s", "enp6s0"] } }));
  ACCESS_POINTS.forEach(([ssid, strength, secure], i) => bus.export(aps[i], iface(`${NM}.AccessPoint`, {
    props: { Ssid: ["ay", Buffer.from(ssid)], Strength: ["y", strength], WpaFlags: ["u", 0],
             RsnFlags: ["u", secure ? 0x188 : 0], Flags: ["u", secure ? 1 : 0] },
  })));
  bus.export(`${P}/ActiveConnection/1`, iface(`${NM}.Connection.Active`, { props: { Type: ["s", "802-11-wireless"], Id: ["s", "Lighthouse"] } }));
  const saved = SAVED.map((_, i) => `${P}/Settings/${i + 1}`);
  bus.export(`${P}/Settings`, iface(`${NM}.Settings`, { methods: { ListConnections: ["", "ao", () => saved] } }));
  SAVED.forEach((ssid, i) => bus.export(saved[i], iface(`${NM}.Settings.Connection`, {
    methods: { GetSettings: ["", "a{sa{sv}}", () => ({
      connection: { id: new Variant("s", ssid), type: new Variant("s", "802-11-wireless") },
      "802-11-wireless": { ssid: new Variant("ay", Buffer.from(ssid)) },
    })] },
  })));
}

const BT: [string, string, string, boolean, boolean, number][] = [
  ["Lumen Buds", "E4:5A:11:20:3C:91", "audio-headphones", true, true, 82],
  ["Harbor Keys", "C8:17:9E:44:02:AB", "input-keyboard", true, true, 64],
  ["Tidal Mouse", "D2:6B:31:8F:70:1E", "input-mouse", true, false, -1],
  ["Kitchen Speaker", "F0:99:2A:5D:13:C4", "audio-speakers", true, false, -1],
  ["Pebble Controller", "A1:3E:77:09:BD:52", "input-gaming", false, false, -1],
];

function bluez(bus: Bus) {
  const v = (sig: string, value: unknown) => new Variant(sig, value);
  const tree: Record<string, Record<string, Record<string, InstanceType<typeof Variant>>>> = {
    "/org/bluez/hci0": { "org.bluez.Adapter1": {
      Address: v("s", "00:1A:7D:DA:71:13"), Alias: v("s", "harbour-desk"), Name: v("s", "harbour-desk"),
      Powered: v("b", true), Discovering: v("b", false), Discoverable: v("b", false), Pairable: v("b", true),
    } },
  };
  for (const [name, address, icon, paired, connected, battery] of BT) {
    const device: Record<string, Record<string, InstanceType<typeof Variant>>> = { "org.bluez.Device1": {
      Address: v("s", address), Alias: v("s", name), Name: v("s", name), Icon: v("s", icon), Paired: v("b", paired),
      Trusted: v("b", paired), Connected: v("b", connected), Adapter: v("o", "/org/bluez/hci0"),
    } };
    if (battery >= 0) device["org.bluez.Battery1"] = { Percentage: v("y", battery) };
    tree["/org/bluez/hci0/dev_" + address.replaceAll(":", "_")] = device;
  }
  bus.export("/", iface("org.freedesktop.DBus.ObjectManager", { methods: { GetManagedObjects: ["", "a{oa{sa{sv}}}", () => tree] } }));
  for (const [path, ifaces] of Object.entries(tree)) {
    for (const [name, props] of Object.entries(ifaces)) {
      const spec: Spec = { props: Object.fromEntries(Object.entries(props).map(([k, val]) => [k, [val.signature, val.value]])) };
      if (name === "org.bluez.Adapter1") spec.methods = { StartDiscovery: ["", "", () => {}], StopDiscovery: ["", "", () => {}] };
      bus.export(path, iface(name, spec));
    }
  }
}

const TRACK_LENGTH = 247_000_000n;

function mpris(bus: Bus, art: string) {
  const started = Date.now();
  const path = "/org/mpris/MediaPlayer2";
  bus.export(path, iface("org.mpris.MediaPlayer2", {
    props: { Identity: ["s", "Tidepool"], CanQuit: ["b", false], CanRaise: ["b", false], HasTrackList: ["b", false],
             DesktopEntry: ["s", "tidepool"], SupportedUriSchemes: ["as", []], SupportedMimeTypes: ["as", []] },
  }));
  const noop = () => {};
  bus.export(path, iface("org.mpris.MediaPlayer2.Player", {
    props: {
      PlaybackStatus: ["s", "Playing"], Rate: ["d", 1.0], Volume: ["d", 0.8], MinimumRate: ["d", 1.0], MaximumRate: ["d", 1.0],
      Metadata: ["a{sv}", {
        "mpris:trackid": new Variant("o", "/org/tidepool/track/7"), "xesam:title": new Variant("s", "Lanterns Over Still Water"),
        "xesam:artist": new Variant("as", ["Mira Okafor"]), "xesam:album": new Variant("s", "Harbour Lights"),
        "mpris:length": new Variant("x", TRACK_LENGTH), "mpris:artUrl": new Variant("s", "file://" + art),
      }],
      Position: ["x", () => (96_000_000n + BigInt(Date.now() - started) * 1000n) % TRACK_LENGTH],
      CanGoNext: ["b", true], CanGoPrevious: ["b", true], CanPlay: ["b", true], CanPause: ["b", true], CanSeek: ["b", true],
      CanControl: ["b", true], LoopStatus: ["s", "None"], Shuffle: ["b", false],
    },
    methods: { PlayPause: ["", "", noop], Play: ["", "", noop], Pause: ["", "", noop], Next: ["", "", noop],
               Previous: ["", "", noop], Stop: ["", "", noop], Seek: ["x", "", noop], SetPosition: ["ox", "", noop] },
    signals: { Seeked: "x" },
  }));
}

export async function startSystemFakes(address: string) {
  const bus = connect(address);
  networkManager(bus);
  bluez(bus);
  await bus.requestName(NM, 4);
  await bus.requestName("org.bluez", 4);
  return bus;
}

export async function startSessionFakes(address: string, art: string) {
  const bus = connect(address);
  mpris(bus, art);
  await bus.requestName("org.mpris.MediaPlayer2.tidepool", 4);
  return bus;
}

const TRAY: [string, string, string][] = [
  ["syncthing", "Syncthing", "syncthing"], ["steam", "Steam", "steam"], ["discord", "Discord", "discord"],
  ["nextcloud", "Nextcloud", "Nextcloud"], ["keepassxc", "KeePassXC", "keepassxc"],
];
const MENU = ["Open Web UI", "Pause all devices", "", "Rescan all folders", "Restart", "", "Quit"];

function menuEntry(id: number, label: string): [number, Record<string, InstanceType<typeof Variant>>, unknown[]] {
  return [id, label ? { label: new Variant("s", label), enabled: new Variant("b", true), visible: new Variant("b", true) }
                    : { type: new Variant("s", "separator") }, []];
}

export async function startTray(address: string) {
  const buses: Bus[] = [];
  for (const [n, [id, title, icon]] of TRAY.entries()) {
    const bus = connect(address);
    buses.push(bus);
    bus.export("/StatusNotifierItem", iface("org.kde.StatusNotifierItem", {
      props: { Category: ["s", "ApplicationStatus"], Id: ["s", id], Title: ["s", title],
               Status: ["s", id === "discord" ? "NeedsAttention" : "Active"], IconName: ["s", icon], IconThemePath: ["s", ""],
               ItemIsMenu: ["b", false], Menu: ["o", "/MenuBar"], WindowId: ["i", 0], ToolTip: ["(sa(iiay)ss)", [icon, [], title, ""]] },
      methods: { Activate: ["ii", "", () => {}], SecondaryActivate: ["ii", "", () => {}], ContextMenu: ["ii", "", () => {}], Scroll: ["is", "", () => {}] },
    }));
    bus.export("/MenuBar", iface("com.canonical.dbusmenu", {
      props: { Version: ["u", 3], Status: ["s", "normal"], TextDirection: ["s", "ltr"], IconThemePath: ["as", []] },
      methods: {
        GetLayout: ["iias", "u(ia{sv}av)", () => [1, [0, { "children-display": new Variant("s", "submenu") },
          MENU.map((label, i) => new Variant("(ia{sv}av)", menuEntry(i + 1, label)))]]],
        GetGroupProperties: ["aias", "a(ia{sv})", (ids: number[]) => ids.filter((i) => i > 0 && i <= MENU.length).map((i) => menuEntry(i, MENU[i - 1]).slice(0, 2))],
        GetProperty: ["is", "v", () => new Variant("s", "")],
        Event: ["isvu", "", () => {}],
        EventGroup: ["a(isvu)", "ai", () => []],
        AboutToShow: ["i", "b", () => false],
        AboutToShowGroup: ["ai", "aiai", () => [[], []]],
      },
      signals: { LayoutUpdated: "ui" },
    }));
    const name = `org.kde.StatusNotifierItem-${process.pid}-${n + 1}`;
    await bus.requestName(name, 4);
    const watcher = await bus.getProxyObject("org.kde.StatusNotifierWatcher", "/StatusNotifierWatcher");
    await watcher.getInterface("org.kde.StatusNotifierWatcher").RegisterStatusNotifierItem(name);
  }
  return buses;
}

export async function notify(bus: Bus, app: string, summary: string, body: string, urgency = 1, icon = "") {
  const proxy = await bus.getProxyObject("org.freedesktop.Notifications", "/org/freedesktop/Notifications");
  return proxy.getInterface("org.freedesktop.Notifications")
    .Notify(app, 0, icon, summary, body, [], { urgency: new Variant("y", urgency) }, 8000);
}
