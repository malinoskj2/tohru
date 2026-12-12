# Installing Tohru

**Supported: Wayland only.** Tohru is a set of Wayland clients. It needs a compositor
with `wlr-layer-shell` (Hyprland, Sway, labwc, Wayfire, river, niri and others; not
GNOME's Mutter and not X11). Hyprland is the tested compositor. Without
`ext-workspace-v1` or Hyprland IPC the bar has no workspace ribbon. See
[standalone.md](standalone.md#capabilities-not-compositor-names) for the full
capability matrix.

| Route | For | What you get |
|---|---|---|
| [Nix flake and Home Manager](#nix-first-class) | NixOS, or any distribution with Nix | Everything, including voice, the greeter module and the Hyprland plugin. The best-tested route |
| [Debian / Ubuntu .deb](#debian-and-ubuntu) | Debian 13, Ubuntu 26.04 LTS | A normal package built against the distribution's libraries |
| [Arch package](#arch-linux) | Arch Linux | A `.pkg.tar.zst` and an AUR-ready `PKGBUILD` |
| [AppImage](#appimage) | Any x86_64 or aarch64 distribution | One self-contained file, nothing to install |
| [BPF binfmt tarball](#bpf-binfmt-tarball-linux-73) | Linux 7.3+ | Relocatable binaries that run in place, with no wrappers |
| [Release tarball](manual-install.md#use-a-release) | glibc 2.35+ distributions | The prebuilt runtime and helpers, linked against your system libraries |
| [From source](#from-source) | Anyone with Rust 1.90+ | `./build.sh` builds everything this checkout's `bin/` runs |

Every route except Nix leaves out the Hyprland effects plugin and the voice service
(see [Not included outside Nix](#not-included-outside-nix)). After any route,
continue at [After installing](#after-installing).

## Verifying a download

Every release file is listed in `SHA256SUMS` and carries a build-provenance
attestation that shows this repository's release workflow built it, and from which
commit. Check both before installing (`gh` is the GitHub CLI):

```sh
sha256sum --check --ignore-missing SHA256SUMS
gh attestation verify Tohru-x86_64.AppImage --repo malinoskj2/tohru   # each file you downloaded
```

## GPU drivers

Tohru draws with Vulkan (or EGL) through your system's GPU driver, and every route
uses the driver your distribution installed. Nothing bundles a GPU driver.

- Install your GPU's Vulkan driver: Mesa (`mesa-vulkan-drivers` on Debian and
  Ubuntu, `vulkan-radeon`, `vulkan-intel` or `vulkan-swrast` on Arch) or NVIDIA's
  proprietary driver with its Vulkan ICD.
- `vulkaninfo --summary` (from `vulkan-tools`) should list your GPU.
- Development used an NVIDIA GPU. Other GPUs are expected to work but are less tested.
- The AppImage and the BPF binfmt tarball carry their own glibc (currently 2.44) and
  load your driver into it. A driver built for a newer glibc than the bundled one
  will not load. The AppImage prints a warning when your system's glibc is newer.
  The fix is a newer Tohru release, or the .deb, Arch or Nix route.

## Nix (first-class)

Nix is the primary, best-tested way to run Tohru. It needs no FHS libraries and
includes the voice service and the Hyprland plugin. [nix.md](nix.md) covers every
option.

```sh
nix run github:malinoskj2/tohru            # try the bar
```

```nix
{
  inputs.tohru.url = "github:malinoskj2/tohru";
  # Home Manager:
  #   imports = [ inputs.tohru.homeManagerModules.default ];
  #   programs.tohru = { enable = true; systemd.enable = true; };
}
```

On a non-NixOS distribution, Nix's Mesa is not your system's driver. Use the .deb,
Arch, AppImage or binfmt route there instead, or run Nix programs through a GL/Vulkan
wrapper such as nixGL.

The Hyprland plugin is pinned to **Hyprland 0.57.2** (see
[nix.md](nix.md#hyprland-plugin)). It hooks private compositor functions, so it loads
only into the exact Hyprland build it was compiled against. The shell itself works
with any Hyprland that has layer-shell.

## Debian and Ubuntu

Each release has a `.deb` for Debian 13 (trixie) and for Ubuntu 26.04 LTS, built in
that distribution's own container against its libraries. Pick the one for your system:

```sh
sudo apt install ./tohru_0.1.0-1~deb13_amd64.deb        # Debian 13
sudo apt install ./tohru_0.1.0-1~ubuntu26.04_amd64.deb  # Ubuntu 26.04
```

The package installs into `/usr/lib/tohru` and links the commands into `/usr/bin`.
It depends on PAM, the Wayland client libraries, libEGL, the Vulkan loader and
`wayland-utils` (which `tohru doctor` uses to check for layer-shell). It
recommends PipeWire's PulseAudio server, NetworkManager, BlueZ, `swayidle`, `wl-clipboard`, Noto and DejaVu fonts, and a compositor
(`hyprland | sway | labwc | wayfire`).

## Arch Linux

Each release has `tohru-VERSION-1-x86_64.pkg.tar.zst`, built in an Arch container,
and the `PKGBUILD` it came from, pinned to the release's source archive. The
`PKGBUILD` is AUR-ready: it builds from the tagged source and the pinned Pleamar
archive with the system's Rust.

```sh
sudo pacman -U tohru-0.1.0-1-x86_64.pkg.tar.zst
# or build it yourself:
mkdir tohru-pkg && cd tohru-pkg && cp /path/to/PKGBUILD . && makepkg -si
```

Optional dependencies (`pacman -Qi tohru`) name what each popup needs: `pipewire-pulse`,
`networkmanager`, `bluez`, `swayidle` and a Vulkan driver.

## AppImage

`Tohru-x86_64.AppImage` (and `-aarch64`) runs on any glibc distribution with no
installation and no root. It bundles the runtime, the helpers, glibc and the C++
runtime. It uses the system's PAM (so the lock screen checks passwords the way your
login does), GPU driver, fonts and compositor, and expects systemd and logind,
`setsid` and `sh`, and `wayland-info` (from `wayland-utils`) for `tohru doctor`'s
layer-shell check. The BPF binfmt tarball has the same needs.

```sh
chmod +x Tohru-x86_64.AppImage
./Tohru-x86_64.AppImage --version
./Tohru-x86_64.AppImage doctor
./Tohru-x86_64.AppImage                      # starts the bar (tohru-run)
./Tohru-x86_64.AppImage tohru-launcher-run   # any bundled command by name
./Tohru-x86_64.AppImage launcher toggle      # anything else goes to the tohru CLI
```

An AppImage mounts itself with FUSE (`fusermount3` from `fuse3`). Without FUSE, as in
a container, set `APPIMAGE_EXTRACT_AND_RUN=1`, or unpack it once with
`--appimage-extract` and run `squashfs-root/AppRun`. For keybindings and services,
unpack it to a fixed place and use the commands in its `bin/`:

```sh
./Tohru-x86_64.AppImage --appimage-extract && mv squashfs-root ~/.local/opt/tohru
export PATH="$HOME/.local/opt/tohru/bin:$PATH"
```

## BPF binfmt tarball (Linux 7.3+)

`tohru-x86_64-linux-origin.tar.gz` holds the same bundle as the AppImage, but its
binaries run directly from wherever you unpack them. Each one names its ELF
interpreter (the dynamic loader) relative to itself: `$ORIGIN/../lib/ld-linux-x86-64.so.2`.
The kernel cannot resolve `$ORIGIN` itself, so a small BPF program does it. Linux 7.3
lets a BPF program act as a `binfmt_misc` handler and choose the interpreter at exec
time. `binfmt/install.sh` registers Tohru's handler, `tohru_origin`.

Requirements, all checked by the installer:

- **Linux 7.3 or newer** (`uname -r`).
- **BPF-backed binfmt_misc**: a kernel built with `CONFIG_BINFMT_MISC=y` (or `m`),
  `CONFIG_BINFMT_MISC_BPF=y`, `CONFIG_BPF_SYSCALL=y` and BTF
  (`CONFIG_DEBUG_INFO_BTF=y`, so `/sys/kernel/btf/vmlinux` exists). Check with
  `zgrep BINFMT_MISC_BPF /proc/config.gz` or `grep BINFMT_MISC_BPF /boot/config-$(uname -r)`.
- `binfmt_misc` and the BPF filesystem mountable at `/proc/sys/fs/binfmt_misc` and
  `/sys/fs/bpf`. systemd mounts both, and the installer mounts them if needed.
- **Root, once**, to load the handler and register it.

```sh
tar -xzf tohru-x86_64-linux-origin.tar.gz
sudo tohru/binfmt/install.sh        # now and at every boot (a systemd unit)
tohru/binfmt/install.sh status      # no root needed
export PATH="$PWD/tohru/bin:$PATH"
tohru --version && tohru doctor
```

`install.sh` copies the handler and its loader to `/usr/local/lib/tohru-origin`
(root-owned, so the boot unit never runs files a user can change). It pins the BPF
program at `/sys/fs/bpf/tohru_origin` and registers the `binfmt_misc` entry
`tohru-origin`. For later boots it writes `/etc/binfmt.d/tohru-origin.conf`, which
`systemd-binfmt` registers along with every other entry, and enables
`tohru-origin-binfmt.service`, which loads the BPF program and registers the entry just before
`systemd-binfmt` runs. Running `sudo /usr/local/lib/tohru-origin/tohru-origin-binfmt start`
reloads the program and registers the entry again.
`sudo tohru/binfmt/install.sh --no-boot` registers it only until the next reboot.
`sudo tohru/binfmt/install.sh uninstall` removes all of it. On a distribution that keeps
`/etc/systemd/system` or `/etc/binfmt.d` read-only, set `TOHRU_ORIGIN_UNIT_DIR` (for
example `/etc/systemd/system.control`) or `TOHRU_ORIGIN_BINFMT_DIR` for every
`install.sh` command.
If you later boot a kernel older than 7.3 or one without BTF, the unit and the
`/etc/binfmt.d/tohru-origin.conf` entry fail at every boot. Remove them with
`sudo tohru/binfmt/install.sh uninstall`, or delete that file by hand.

To check that the handler is active:

```console
$ cat /proc/sys/fs/binfmt_misc/tohru-origin
enabled
bpf tohru_origin
flags:
$ tohru/bin/tohru-portability --help >/dev/null && echo works
works
```

The handler matches only ELF files whose interpreter starts with `$ORIGIN/`. It
resolves `$ORIGIN` to the directory the executable really lives in, following
symlinks. It never matches setuid or setgid files. It cannot see file capabilities:
BPF programs on Linux 7.3 may read only `user.*` and `security.bpf.*` extended
attributes, not `security.capability`, so never give these binaries capabilities with
`setcap`. Without the handler, running one fails with "No such file or
directory" (the kernel looks for a loader literally named `$ORIGIN/...`).

**Older kernels, or without root:** `tohru/relocate` rewrites each binary's
interpreter to the bundled loader's absolute path. Run it again after moving the
tree, and use `tohru/relocate --undo` to go back to the `$ORIGIN` form.

```sh
tar -xzf tohru-x86_64-linux-origin.tar.gz && tohru/relocate
export PATH="$PWD/tohru/bin:$PATH"
```

## From source

You need Rust 1.90 or newer, a C and C++ compiler, `pkg-config`, the development
files for fontconfig, wayland, libxkbcommon, linux-pam and libffi, plus `curl`,
`git`, `tar`, `base64` and `sha256sum`. On Debian or Ubuntu,
`sudo packaging/debian/deps.sh` installs them (Rust through rustup).

```sh
git clone https://github.com/malinoskj2/tohru && cd tohru
./build.sh                     # patched Pleamar runtime + every native helper in desktop/
export PATH="$PWD/bin:$PATH"
tohru doctor
tohru session-units --output ./units --prefix "$PWD/bin"
```

`./build.sh` prepares the pinned Pleamar source in `.tmp/pleamar-runtime`, builds
it and the `desktop/` crate, and links `bin/pleamar` to the runtime, so every
script in `bin/` and every generated unit finds it. `./build.sh --reprepare` starts
the runtime tree again (after the pin or patches change).
`./build.sh install --destdir DIR --prefix /usr` stages the installed layout the
packages use. [manual-install.md](manual-install.md) has the details.

## After installing

```sh
tohru doctor                    # what works, what is missing, and why
tohru-run &                     # the bar
tohru-session-run & tohru-launcher-run &
tohru-notifications-run &       # only if no other notification daemon runs
```

To start them with your session, generate systemd user units with
`tohru session-units` and follow [standalone.md](standalone.md#services-and-environment).
Bind `tohru launcher toggle`, `tohru session toggle` and the audio commands to keys
in your compositor (see the [README](../README.md#using-it)).

## Not included outside Nix

- **The Hyprland plugin** (focus dips, title bars, chooser sheets). It must match one
  Hyprland build exactly (0.57.2 today), so distribution packages cannot ship it.
  Build it yourself against your Hyprland's headers
  ([manual-install.md](manual-install.md#hyprland-plugin)), or use Nix.
- **The voice service** (`tohru-voice`). It needs ONNX Runtime, which Debian and
  Ubuntu do not package. Build it from `voice/` ([native-voice.md](native-voice.md#build)).
  Voice is off by default and turns on only once `assistant.vad_model` and
  `assistant.asr_model` are set.
