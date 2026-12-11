#!/usr/bin/env bash
# Usage: tools/component-shots.sh [--out DIR] [--only NAME[,NAME...]] [--compositor hyprland|sway] [--jobs N] [--list] [--keep]
set -euo pipefail
root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
tool=$root/tools/component-shots
links=$root/.tmp/component-shots/build

compositor=
previous=
for arg in "$@"; do
    if [[ $arg == --list ]]; then exec node "$tool/main.ts" --list; fi
    if [[ $previous == --compositor ]]; then compositor=$arg; fi
    if [[ $arg == --compositor=* ]]; then compositor=${arg#--compositor=}; fi
    previous=$arg
done

command -v node >/dev/null || { echo 'component-shots: node is not on PATH' >&2; exit 2; }

mkdir -p "$links"
nix build "$root#tohru" "$root#pleamar-runtime" "$root#component-shots-tools" --out-link "$links/result" >"$links/build.log" 2>&1 \
    || { tail -n 30 "$links/build.log" >&2; exit 2; }
nix build 'nixpkgs#papirus-icon-theme' --out-link "$links/papirus" >>"$links/build.log" 2>&1 \
    || { tail -n 30 "$links/build.log" >&2; exit 2; }
if [[ ! -d $tool/node_modules ]]; then
    npm ci --prefix "$tool" --no-audit --no-fund >"$links/npm.log" 2>&1 || { tail -n 30 "$links/npm.log" >&2; exit 2; }
fi
export PATH=$links/result-2/bin:$PATH
# The desktop's Hyprland release, patched to nest in the tool's sway whatever protocol versions that sway offers.
if [[ $compositor != sway ]]; then
    if nix build "$root#component-shots-hyprland" --out-link "$links/hyprland" >>"$links/build.log" 2>&1; then
        export PATH=$links/hyprland/bin:$PATH
    else
        printf 'component-shots: the nested Hyprland did not build (%s); using the Hyprland on PATH or sway\n' "$links/build.log" >&2
    fi
fi

cmd=(node "$tool/main.ts" --package "$links/result" --runtime "$links/result-1/bin/pleamar" --icons "$links/papirus/share" "$@")
if [[ -n ${GPU_LEASE_ID:-} ]]; then
    exec "${cmd[@]}"
fi
sessions=$("${cmd[@]}" --sessions)
# Measured peak: about 1.6 GiB per session, with either compositor.
exec gpu-run --vram "$((1024 + sessions * 1792))MiB" --name "Tohru component screenshots ($sessions sessions)" -- "${cmd[@]}"
