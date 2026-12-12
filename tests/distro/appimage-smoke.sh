#!/bin/sh
# Usage: tests/distro/appimage-smoke.sh APPIMAGE
# Runs the AppImage on a non-Nix system without FUSE or a display: --version, doctor,
# a bundled native command and a scene check through the bundled runtime.
set -u
appimage=$(cd -- "$(dirname -- "$1")" && pwd)/$(basename -- "$1")
failed=0
check() {
    if "$@"; then printf 'PASS: %s\n' "$*"; else printf 'FAIL(%s): %s\n' "$?" "$*"; failed=1; fi
}
[ ! -e /nix ] || printf 'note: /nix exists here; the AppImage must not use it\n'
grep -m1 PRETTY_NAME /etc/os-release
work=$(mktemp -d)
cd "$work" || exit 1
export APPIMAGE_EXTRACT_AND_RUN=1 XDG_RUNTIME_DIR="$work/run" HOME="$work/home"
mkdir -p "$XDG_RUNTIME_DIR" "$HOME"
chmod 700 "$XDG_RUNTIME_DIR"

check sh -c "'$appimage' --version | grep -q '^tohru '"
check sh -c "'$appimage' tohru-portability --help >/dev/null"
# No display here, so doctor reports required failures (exit 1) but must run and answer in JSON.
check sh -c "'$appimage' doctor --json > doctor.json; [ \$? -le 3 ] && grep -q '\"exit_code\"' doctor.json"
check sh -c "'$appimage' --appimage-extract >/dev/null"
check squashfs-root/bin/pleamar --check squashfs-root/shell/bar.plm
[ "$failed" = 0 ] && echo APPIMAGE-SMOKE-OK || echo APPIMAGE-SMOKE-FAILED
exit "$failed"
