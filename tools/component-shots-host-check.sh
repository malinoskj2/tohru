#!/usr/bin/env bash
# Usage: tools/component-shots-host-check.sh [component-shots options]
# Runs every component in the default Hyprland mode and prints counts, timing and the compositor that served it.
set -uo pipefail
root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
out=$root/.tmp/component-shots/host-check-$(date +%H%M%S)
log=$out.log
mkdir -p "$(dirname "$out")"

started=$(date +%s)
"$root/tools/component-shots.sh" --out "$out" "$@" >"$log" 2>&1
status=$?
elapsed=$(($(date +%s) - started))

hyprland=$root/.tmp/component-shots/build/hyprland/bin/Hyprland
if grep -q 'nested Hyprland could not start' "$log"; then
    compositor="sway (Hyprland fell back)"
elif grep -q 'nested Hyprland did not build' "$log"; then
    compositor="Hyprland on PATH (the patched build failed)"
elif [[ -x $hyprland ]]; then
    compositor="Hyprland $("$hyprland" --version 2>/dev/null | head -n 1 | cut -d' ' -f2)"
else
    compositor=unknown
fi

if [[ -f $out/manifest.json ]]; then
    node -e '
        const m = JSON.parse(require("fs").readFileSync(process.argv[1], "utf8"));
        console.log(`captured ${m.components.length}, failed ${m.failed.length}`);
        const reasons = new Map();
        for (const f of m.failed) reasons.set(f.reason, [...(reasons.get(f.reason) ?? []), f.name]);
        for (const [reason, names] of reasons) console.log(`  ${names.length} × ${reason.slice(0, 300)}\n    ${names.join(", ")}`);
    ' "$out/manifest.json"
else
    echo "no manifest; the run stopped early"
fi
echo "compositor: $compositor"
echo "wall time: ${elapsed} s (tool total: $(grep -m1 '^total ' "$out/timings.txt" 2>/dev/null | cut -d' ' -f2-))"
echo "exit: $status"
echo "output: $out"
echo "log: $log"
[[ $status -eq 0 && $compositor == Hyprland\ [0-9]* ]]
