#!/usr/bin/env bash
# Usage: tools/component-shots.sh [--out DIR] [--only NAME[,NAME...]] [--compositor hyprland|sway] [--list] [--keep]
set -euo pipefail
root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
tool=$root/tools/component-shots
links=$root/.tmp/component-shots/build

for arg in "$@"; do
    if [[ $arg == --list ]]; then exec node "$tool/main.ts" --list; fi
done

for need in node sway swaymsg swaybg grim magick dbus-daemon python3; do
    command -v "$need" >/dev/null || { printf 'component-shots: %s is not on PATH\n' "$need" >&2; exit 2; }
done

mkdir -p "$links"
nix build "$root#tohru" "$root#pleamar-runtime" --out-link "$links/result" >"$links/build.log" 2>&1 \
    || { tail -n 30 "$links/build.log" >&2; exit 2; }
nix build 'nixpkgs#papirus-icon-theme' --out-link "$links/papirus" >>"$links/build.log" 2>&1 \
    || { tail -n 30 "$links/build.log" >&2; exit 2; }
if [[ ! -d $tool/node_modules ]]; then
    npm ci --prefix "$tool" --no-audit --no-fund >"$links/npm.log" 2>&1 || { tail -n 30 "$links/npm.log" >&2; exit 2; }
fi

cmd=(node "$tool/main.ts" --package "$links/result" --runtime "$links/result-1/bin/pleamar" --icons "$links/papirus/share" "$@")
if [[ -n ${GPU_LEASE_ID:-} ]] || ! command -v gpu-run >/dev/null; then
    exec "${cmd[@]}"
fi
exec gpu-run --vram 6GiB --name "Tohru component screenshots" -- "${cmd[@]}"
