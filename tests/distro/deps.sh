#!/bin/sh
# Installs what tests/distro/session.sh needs, as root: a headless compositor, capture,
# input injection, a CPU Vulkan driver, D-Bus, the host tools an AppImage or tarball does not
# bundle (systemd, wayland-info), and a compiler for the pointer helper.
set -eu
. /etc/os-release
case "$ID" in
    debian|ubuntu)
        export DEBIAN_FRONTEND=noninteractive
        apt-get update
        apt-get install -y --no-install-recommends sway grim wf-recorder wtype jq dbus dbus-bin systemd wayland-utils \
            mesa-vulkan-drivers libnotify-bin gcc libc6-dev libwayland-dev libwayland-bin diffutils \
            gawk procps fonts-noto-core fonts-dejavu-core
        ;;
    arch|archlinux)
        pacman -Syu --noconfirm --needed sway grim wf-recorder wtype jq dbus systemd wayland-utils vulkan-swrast libnotify \
            gcc wayland diffutils gawk procps-ng noto-fonts ttf-dejavu libcap
        # Arch gives sway cap_sys_nice, and a file with capabilities cannot run under no_new_privs.
        setcap -r /usr/bin/sway 2>/dev/null || true
        ;;
    *) printf 'deps.sh: unsupported distribution %s\n' "$ID" >&2; exit 2 ;;
esac
