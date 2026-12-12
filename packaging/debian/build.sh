#!/usr/bin/env bash
# Usage: packaging/debian/build.sh OUT_DIR
# Run from the repository root in a Debian or Ubuntu system (a container is fine) after
# packaging/debian/deps.sh. Builds with ./build.sh against the distribution's libraries
# and writes OUT_DIR/tohru_VERSION-1~DISTRO_ARCH.deb.
set -euo pipefail
out=$(mkdir -p -- "$1" && cd -- "$1" && pwd)
version=$(cat "$(dirname -- "$0")/../../VERSION")
# A prerelease (0.2.0-rc1) sorts before its release as 0.2.0~rc1.
version=${version//-/\~}
[[ $version =~ ^[0-9][A-Za-z0-9.+~]*$ ]] || { printf 'Not a Debian version: %s\n' "$version" >&2; exit 2; }
# shellcheck source=/dev/null
. /etc/os-release
case $ID in
    debian) suffix=deb${VERSION_ID%%.*} ;;
    ubuntu) suffix=ubuntu$VERSION_ID ;;
    *) printf 'Not Debian or Ubuntu: %s\n' "$ID" >&2; exit 2 ;;
esac
arch=$(dpkg --print-architecture)
full=$version-1~$suffix

./build.sh
stage=$(mktemp -d)
trap 'rm -rf -- "$stage"' EXIT
./build.sh install --destdir "$stage/root" --prefix /usr
mkdir -p "$stage/root/usr/share/doc/tohru"
cp LICENSE "$stage/root/usr/share/doc/tohru/copyright"

# Linked libraries from dpkg-shlibdeps; the rest are loaded at run time, so name them here.
mkdir -p "$stage/shlibs/debian"
printf 'Source: tohru\n\nPackage: tohru\nArchitecture: any\n' > "$stage/shlibs/debian/control"
elves=()
for file in "$stage"/root/usr/lib/tohru/bin/*; do
    [[ $(head -c 4 "$file" | tail -c 3) == ELF ]] && elves+=("$file")
done
linked=$(cd "$stage/shlibs" && dpkg-shlibdeps -O "${elves[@]/#/-e}" | sed -n 's/^shlibs:Depends=//p')

mkdir -p "$stage/root/DEBIAN"
cat > "$stage/root/DEBIAN/control" <<CONTROL
Package: tohru
Version: $full
Architecture: $arch
Maintainer: Tohru project <https://github.com/malinoskj2/tohru/issues>
Installed-Size: $(du -sk "$stage/root/usr" | cut -f1)
Depends: $linked, bash, coreutils, util-linux, systemd, libpam-runtime, libwayland-client0, libwayland-egl1, libegl1, libvulkan1, wayland-utils, mesa-vulkan-drivers | vulkan-icd
Recommends: pipewire-pulse | pulseaudio, network-manager, bluez, swayidle, wl-clipboard, libnotify-bin, xdg-terminal-exec, fonts-noto-core, fonts-dejavu-core, hyprland | sway | labwc | wayfire
Suggests: grim, mpvpaper, python3
Section: x11
Priority: optional
Homepage: https://github.com/malinoskj2/tohru
Description: glassy Wayland desktop shell
 Tohru is a bar, its popups, a launcher, notifications, a lock screen and a
 polkit agent for Wayland compositors with wlr-layer-shell (Hyprland, Sway,
 labwc, Wayfire and others), run by its own patched build of Pleamar.
 .
 Wayland only. The optional Hyprland effects plugin is not included.
CONTROL
dpkg-deb --root-owner-group --build "$stage/root" "$out/tohru_${full}_${arch}.deb"
printf '%s\n' "$out/tohru_${full}_${arch}.deb"
