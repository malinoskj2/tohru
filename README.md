<h1 align="center">Tohru</h1>

<p align="center">
  <img src="shell/brand/mascot.png" width="200" alt="Tohru's mascot, a small glass jellybean dragon">
</p>

<p align="center">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue" alt="License: MIT"></a>
  <a href="flake.nix"><img src="https://img.shields.io/badge/Nix-flake-5277C3?logo=nixos&logoColor=white" alt="Nix flake"></a>
  <a href="#status"><img src="https://img.shields.io/badge/platform-x86__64%20%7C%20aarch64--linux-lightgrey" alt="Platform: x86_64-linux and aarch64-linux"></a>
  <a href="hyprland/README.md"><img src="https://img.shields.io/badge/Hyprland-0.57.2-58E1FF" alt="Hyprland 0.57.2"></a>
  <a href="runtime/pleamar/pin.json"><img src="https://img.shields.io/badge/Pleamar-0.8.13-1f6feb" alt="Pleamar 0.8.13"></a>
  <a href="#status"><img src="https://img.shields.io/badge/status-experimental-orange" alt="Status: experimental"></a>
</p>

<p align="center">
  <b>A glassy Linux Wayland desktop shell, written as <a href="https://github.com/k4ditano/pleamar">Pleamar</a> scenes.</b>
</p>

Tohru (透, "clear, passing through") is a bar, its popups and the rest of a desktop shell, built from `.plm` scene files, Luau logic and WGSL shaders and run by a patched build of Pleamar 0.8.13. An optional Hyprland plugin adds window effects.

## What's in it

- **The bar**: a workspace ribbon with a gliding bead, the focused window's title, status icons and the clock.
- **Popups**: sound (per-app volume, outputs and inputs), calendar, network, media, Bluetooth, wallpaper, system tray, info and about.
- **Notifications**: toasts under the bar and a Notification Center with Do Not Disturb.
- **Launcher, session menu, volume OSD and Settings**, with built-in colour palettes.
- **Lock screen and polkit agent**, in the same clear-glass style.
- **Hyprland plugin** (optional): focus dips, title bars, chooser sheets and launcher recession.

## Quickstart

**Supported: Wayland only**, on a compositor with layer-shell (Hyprland, Sway, labwc, Wayfire, river, niri). Nix is the first-class route. [docs/install.md](docs/install.md) also covers the Debian and Ubuntu `.deb`, the Arch package, the AppImage and the Linux 7.3+ BPF binfmt tarball. The optional Hyprland plugin is pinned to Hyprland 0.57.2 and ships only through Nix.

### With Nix and Home Manager

Try the bar without installing anything:

```sh
nix run github:malinoskj2/tohru
```

To install, add the flake as an input:

```nix
{
  inputs.tohru.url = "github:malinoskj2/tohru";
}
```

Then, in your Home Manager configuration:

```nix
{ inputs, ... }:
{
  imports = [ inputs.tohru.homeManagerModules.default ];

  programs.tohru = {
    enable = true;
    systemd.enable = true;
    settings = {
      bar.preferred_output = ""; # all connected outputs
      bar.mooncoil = false;
      appearance.palette = "nord";
      appearance.corners = true;
      appearance.corner_size = 32;
    };
  };
}
```

`systemd.enable` starts the bar, session menu, launcher and notification daemon as user services with `graphical-session.target`. Your session must import `WAYLAND_DISPLAY`, `PATH` and `XDG_DATA_DIRS` into the systemd user manager before that target starts, and no other notification daemon may run. See [docs/nix.md](docs/nix.md) for every option and for loading the Hyprland plugin.

### Without Nix, from a release

Each release has prebuilt x86_64 and aarch64 tarballs with the patched Pleamar runtime, the scenes and the `bin/` scripts. Check it, unpack it and run it from there:

```sh
arch=$(uname -m)   # x86_64 or aarch64
curl -LO https://github.com/malinoskj2/tohru/releases/latest/download/tohru-$arch-linux.tar.gz
curl -LO https://github.com/malinoskj2/tohru/releases/latest/download/SHA256SUMS
sha256sum --check --ignore-missing SHA256SUMS
gh attestation verify tohru-$arch-linux.tar.gz --repo malinoskj2/tohru
tar -xzf tohru-$arch-linux.tar.gz

export PATH="$PWD/tohru/bin:$PATH"
tohru-run &
tohru-session-run &
tohru-launcher-run &
tohru-notifications-run &   # only if no other notification daemon runs
```

It needs Bash, systemd/logind, coreutils and util-linux, plus glibc 2.35 or newer (Ubuntu 22.04, Debian 12 or later), libxkbcommon, linux-pam, libwayland-client, libwayland-egl, libEGL, a Vulkan loader and driver, and `setsid` and `sh` on `PATH`. The Hyprland plugin is not included.

### Without Nix, from source

You need Rust 1.90 or newer, a C and C++ compiler, `pkg-config`, the development files for fontconfig, wayland, libxkbcommon, linux-pam and libffi, plus `curl`, `git`, `tar`, `base64` and `sha256sum`. At run time you need a Vulkan loader, libglvnd, and `setsid` and `sh` on `PATH`.

```sh
git clone https://github.com/malinoskj2/tohru && cd tohru
./build.sh                    # the patched runtime and the native helpers in desktop/

export PATH="$PWD/bin:$PATH"
tohru doctor
tohru-run &
tohru-session-run &
tohru-launcher-run &
tohru-notifications-run &   # only if no other notification daemon runs
```

[docs/manual-install.md](docs/manual-install.md) covers each step, keeping the processes running, and putting `tohru` on your `PATH`.

## Status

**This is experimental. A lot of it is untested, and some of it is known to be broken.** Expect to read the source when something goes wrong.

- It runs daily on one NixOS desktop (two monitors, NVIDIA). The systemd user units and the notification daemon run there; most panels have only had a short check.
- Pleamar rasterises text with swash rather than Pango, so letter shapes can differ slightly from GTK and Qt apps.
- On light panels the calendar's month rail still draws its dark-glass track, which barely shows.
- A popup opened from the CLI (a keybind) closes with Escape or `tohru panel close`, not with a click outside it. Closing on an outside click needs an xdg_popup grab, which needs the serial of a real input event; a grab made without one, tried in a nested Hyprland 0.56.2, left Hyprland closing every later popup the moment it opened.
- The workspace switcher can only switch to workspaces the compositor already reports. It cannot create one.
- The workspace switcher's motion is built from Pleamar springs. It starts 50 to 100 ms after the switch, because Pleamar gathers Hyprland's workspace events for 50 ms before reporting them.
- The Hyprland plugin registers its animation leaves only once it is loaded, which at startup is after your configuration runs. Set them as shown in `hyprland/examples/effects.lua`. Its unload and damage checks have not been done.
- The native test suites run on a private headless Sway, not Hyprland, and check behaviour rather than looks or performance. They last passed on 2026-11-11. In the bar suite's `--services-only` mode the closing `quit` once took longer than its 10 s limit.
- CI also runs the shell on Hyprland 0.57.2 with the plugin loaded, in a NixOS VM rendering with llvmpipe on a virtio-gpu device (`nix build .#tohru-hyprland-session`). That proves the plugin loads and the shell works beside it, not how the effects look.
- Optional standalone wallpaper and swayidle ownership are available. Layer-shell and systemd/logind are required; workspace/window capabilities depend on the compositor. See [standalone setup](docs/standalone.md). There is no screenshot tool.
- Built for x86_64-linux and aarch64-linux. aarch64 has only been cross-compiled, with its unit tests run under qemu-user; it has not run on ARM hardware. Only tested with an NVIDIA GPU. The high-VRAM voice profile needs CUDA; without it the voice service stays on the CPU profile. Other distributions are checked only in containers, with a headless Sway session; Tohru has not run on one on real hardware.
- Tohru needs its own patched Pleamar build. Stock Pleamar will not run the bar.

## Using it

The `tohru` command sends requests to the running processes. It reports that a request was accepted, not that the action finished. Commands most people bind to keys:

| Command | Action |
|---|---|
| `tohru audio volume up` / `down` | Change the output volume (shows the OSD) |
| `tohru audio mute toggle` | Mute or unmute the output |
| `tohru session toggle` | Open or close the session menu |
| `tohru launcher toggle` | Open or close the launcher |
| `tohru panel toggle sound` | Toggle a popup: `sound`, `calendar`, `network`, `media`, `bluetooth`, `wallpaper`, `tray`, `notifications`, `info`, `about` |
| `tohru panel close` | Close the open popup |
| `tohru notifications toggle` | Open or close the Notification Center (`open`, `close`, `clear`, `seen`, `dnd on\|off\|toggle`) |
| `tohru settings open` | Open Settings, starting it if needed |

For example, in a Hyprland 0.57 Lua configuration:

```lua
hl.bind("SUPER + Space", hl.dsp.exec_cmd("tohru launcher toggle"))
hl.bind("SUPER + Escape", hl.dsp.exec_cmd("tohru session toggle"))
hl.bind("XF86AudioRaiseVolume", hl.dsp.exec_cmd("tohru audio volume up"), { locked = true, repeating = true })
hl.bind("XF86AudioLowerVolume", hl.dsp.exec_cmd("tohru audio volume down"), { locked = true, repeating = true })
hl.bind("XF86AudioMute", hl.dsp.exec_cmd("tohru audio mute toggle"), { locked = true })
```

The bell in the bar shows a dot while a notification has arrived unseen; left-clicking it opens the Notification Center and marks notifications seen, and right-clicking toggles Do Not Disturb. Panels switch to light glass over bright windows and back.

Run `tohru help` for the full list, including per-app volume, output/input selection and `tohru config set`.

## Documentation

- [docs/install.md](docs/install.md): every install route (Nix, .deb, Arch, AppImage, BPF binfmt tarball, source) and the GPU driver requirement.
- [docs/standalone.md](docs/standalone.md): capability matrix, user services, wallpaper/idle, fonts, shortcuts, voice, AEC, greetd and doctor.
- [docs/nix.md](docs/nix.md): flake outputs, Home Manager options, the Hyprland plugin, pinning.
- [docs/manual-install.md](docs/manual-install.md): building and running without Nix.
- [docs/configuration.md](docs/configuration.md): the config file, its keys, and how Nix-managed values and runtime edits combine.
- [docs/architecture.md](docs/architecture.md): processes, how they talk, and what the Pleamar patches add.
- [docs/development.md](docs/development.md): for contributors, live scene reloading with `tohru dev`, local runtime and plugin builds.

## Repository layout

| Path | Contents |
|---|---|
| `shell/` | The Pleamar scenes: `bar.plm` (root) and one folder per feature |
| `bin/` | The `tohru` CLI and the launch wrappers |
| `runtime/` | The `tohru-shell` Rust library (settings, system info) |
| `runtime/pleamar/` | The Pleamar pin, patches, Luau bindings and `prepare.sh` |
| `hyprland/` | The optional `tohru-hyprland` compositor plugin (C++) |
| `nix/`, `flake.nix`, `default.nix` | Nix packaging and the Home Manager module |
| `tests/`, `tools/` | Development tests and reference tooling |
| `.github/` | CI and release workflows and the scripts they share |

## License and credits

Tohru is MIT licensed ([LICENSE](LICENSE)).

- [Pleamar](https://github.com/k4ditano/pleamar) is BSD-3-Clause. Its source is fetched at build time and its license and third-party notices are installed with the runtime. `tools/reference/fixtures/workspace/PLEAMAR-LICENSE` carries its notice for the reference workspace rail code, which was first written inside a vendored Pleamar tree.
- `shell/bar/`, `shell/corners/`, `shell/sound/` and `tools/reference/fixtures/workspace/` carry an additional MIT notice for layouts, assets, shaders and motion code ported from an earlier shell.
- `shell/sound/LICENSE.LUCIDE`, `shell/media/LICENSE.LUCIDE` and `shell/service-assets/LICENSE` are the ISC license for icons from, or based on, [Lucide](https://lucide.dev).
- The Hyprland plugin is MIT (`hyprland/LICENSE`). Its `focus/` and `bars/` components derive from [hyprwm/hyprland-plugins](https://github.com/hyprwm/hyprland-plugins) v0.56.0, ported to Hyprland 0.57 with upstream's API changes, under BSD-3-Clause (`hyprland/UPSTREAM-LICENSE`). See `hyprland/UPSTREAM.md` for provenance.
- The mascot and the bar's dragon mark (`shell/brand/`) are Tohru's own, under the same MIT license.
