#!/usr/bin/env bash
# Usage: tests/distro/session.sh OUT_DIR [--appimage FILE | --tree DIR] [--attach OUTPUT]
#                                [--pointer FILE] [--stay SECONDS]
#
# Runs an installed Tohru (the distribution package by default, an AppImage, or an
# unpacked tarball) in a private headless Sway with the CPU renderer, or with
# --attach in the compositor already named by WAYLAND_DISPLAY, capturing OUTPUT. It drives every
# widget through `tohru` and through real virtual pointer and keyboard input, and
# records the run: OUT_DIR/session.mp4, one PNG per step, logs, doctor.json and
# summary.txt. Exits non-zero when a check fails.
#
# Needs sway, grim, wf-recorder, wtype, dbus-run-session, a Vulkan driver (lavapipe
# is enough), and a C compiler with libwayland-client and wayland-scanner for the
# pointer helper (or a prebuilt one from --pointer).
set -uo pipefail
here=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
repo=$(dirname -- "$(dirname -- "$here")")
args=("$@")
out=${1:?usage: session.sh OUT_DIR [--appimage FILE | --tree DIR] [--attach OUTPUT] [--pointer FILE] [--stay SECONDS]}
shift
mode=package target='' stay=${TOHRU_SESSION_STAY:-20} attach='' pointer_bin=''
while (($#)); do
    case $1 in
        --appimage) mode=appimage; target=$(readlink -f -- "$2"); shift ;;
        --tree) mode=tree; target=$(readlink -f -- "$2"); shift ;;
        --attach) attach=$2; shift ;;
        --pointer) pointer_bin=$(readlink -f -- "$2"); shift ;;
        --stay) stay=$2; shift ;;
        *) printf 'unknown argument %s\n' "$1" >&2; exit 2 ;;
    esac
    shift
done
mkdir -p -- "$out"
out=$(cd -- "$out" && pwd)

if [[ -z ${DBUS_SESSION_BUS_ADDRESS:-} && -z ${TOHRU_SESSION_INNER:-} ]]; then
    TOHRU_SESSION_INNER=1 exec dbus-run-session -- "$0" "${args[@]}"
fi

width=1280 height=720
failed=0
summary=$out/summary.txt
: > "$summary"
log() { printf '%s\n' "$*" | tee -a "$summary"; }
pass() { log "PASS: $*"; }
fail() { log "FAIL: $*"; failed=1; }

work=$(mktemp -d)
export HOME=$work/home XDG_CONFIG_HOME=$work/home/.config
mkdir -p "$HOME"
if [[ -z $attach ]]; then
    export XDG_RUNTIME_DIR=$work/run
    mkdir -p "$XDG_RUNTIME_DIR"
    chmod 700 "$XDG_RUNTIME_DIR"
fi
pids=()
cleanup() {
    for pid in "${pids[@]}"; do kill "$pid" 2>/dev/null; done
    wait 2>/dev/null
}
trap cleanup EXIT

case $mode in
    package) bin=$(dirname -- "$(readlink -f -- "$(command -v tohru)")") ;;
    tree) bin=$target/bin ;;
    appimage)
        (cd "$work" && "$target" --appimage-extract >/dev/null) || { fail "AppImage extracts"; exit 1; }
        bin=$work/squashfs-root/bin
        ;;
esac
export PATH=$bin:$PATH
pleamar=$bin/pleamar
log "mode $mode, commands from $bin"
grep -m1 PRETTY_NAME /etc/os-release | tee -a "$summary"
tohru --version | tee -a "$summary"

if [[ -n $attach ]]; then
    output=$attach
    [[ -n ${WAYLAND_DISPLAY:-} ]] || { fail "--attach needs WAYLAND_DISPLAY"; exit 1; }
    pass "attached to $WAYLAND_DISPLAY, capturing $output"
else
    output=HEADLESS-1
    # Compositor: headless wlroots, CPU renderer, no real input devices.
    cat > "$work/sway.conf" <<CONF
output HEADLESS-1 mode ${width}x${height}@60Hz scale 1 bg #30232b solid_color
default_border none
seat seat0 hide_cursor 0
CONF
    WLR_BACKENDS=headless WLR_HEADLESS_OUTPUTS=1 WLR_LIBINPUT_NO_DEVICES=1 WLR_RENDERER=pixman \
        sway -c "$work/sway.conf" > "$out/sway.log" 2>&1 &
    pids+=($!)
    for _ in $(seq 100); do
        socket=$(ls "$XDG_RUNTIME_DIR"/sway-ipc.*.sock 2>/dev/null | head -n1)
        display=
        for candidate in "$XDG_RUNTIME_DIR"/wayland-*; do
            [[ -S $candidate ]] && { display=${candidate##*/}; break; }
        done
        [[ -n $socket && -n $display ]] && break
        sleep 0.1
    done
    [[ -n ${display:-} ]] || { fail "sway starts"; tail -20 "$out/sway.log"; exit 1; }
    export SWAYSOCK=$socket WAYLAND_DISPLAY=$display XDG_SESSION_TYPE=wayland XDG_CURRENT_DESKTOP=sway
    pass "headless sway on $display"
fi

# Input devices exist before any client binds the seat.
if [[ -z $pointer_bin ]]; then
    pointer_bin=$work/pointer
    wayland-scanner client-header "$repo/tests/bar/virtual-pointer.xml" "$work/virtual-pointer.h"
    wayland-scanner private-code "$repo/tests/bar/virtual-pointer.xml" "$work/virtual-pointer.c"
    cc -std=c11 -O1 -I"$work" -o "$pointer_bin" "$here/pointer.c" "$work/virtual-pointer.c" -lwayland-client \
        2>"$out/pointer-build.log"
fi
coproc POINTER { "$pointer_bin" "$width" "$height"; }
pids+=("$POINTER_PID")
read -r -t 10 ready <&"${POINTER[0]}" && [[ $ready == ready ]] && pass "virtual pointer" || fail "virtual pointer"
wtype -s 2000000000 -k Shift_L & # a virtual keyboard that stays for the run
pids+=($!)
pointer() { printf '%s %s %s\n' "$1" "$2" "$3" >&"${POINTER[1]}"; read -r -t 5 _ <&"${POINTER[0]}"; }

shot() { grim -o "$output" "$out/$1.png"; grim -t ppm -o "$output" "$work/$1.ppm"; }
# Bytes that differ between two same-size PPM captures.
differs() {
    local count
    count=$(cmp -l "$work/$1.ppm" "$work/$2.ppm" 2>/dev/null | wc -l)
    [[ $count -ge ${3:-2000} ]]
}
wait_for_quietly() {
    local limit=$1
    shift
    for _ in $(seq $((limit * 4))); do "$@" >/dev/null 2>&1 && return 0; sleep 0.25; done
    return 1
}
wait_for() {
    local what=$1 limit=$2
    shift 2
    for _ in $(seq $((limit * 4))); do "$@" >/dev/null 2>&1 && return 0; sleep 0.25; done
    fail "$what (waited ${limit}s)"
    return 1
}
say() { "$pleamar" --say "$1" "$2" 2>/dev/null; }
answers() { local reply; reply=$(say "$1" "$2") && [[ -n $reply && $reply != \?* ]]; }
is() { [[ $(say "$1" "get $2") == "$3" ]]; }
closed() { is "$1" "$2" false || ! answers "$1" "get $2"; }
changed() { grim -t ppm -o "$output" "$work/probe.ppm" && differs base probe "${1:-2000}"; }
# Waits for the screen to hold still between two captures, so the next baseline is not mid-animation.
settle() {
    grim -t ppm -o "$output" "$work/settle-a.ppm"
    for _ in $(seq 20); do
        sleep 0.25
        grim -t ppm -o "$output" "$work/settle-b.ppm"
        cmp -s "$work/settle-a.ppm" "$work/settle-b.ppm" && return 0
        mv "$work/settle-b.ppm" "$work/settle-a.ppm"
    done
}


shot 00-empty
wf-recorder -o "$output" -c libx264 -p preset=ultrafast -p crf=30 -r 15 -f "$out/session.mp4" \
    > "$out/wf-recorder.log" 2>&1 &
recorder=$!
pids+=("$recorder")
sleep 1

declare -A processes=()
start() {
    "$1" > "$out/$1.log" 2>&1 &
    processes[$1]=$!
    pids+=($!)
}
start tohru-run
start tohru-launcher-run
start tohru-session-run
start tohru-notifications-run
if wait_for "bar answers" 90 answers tohru 'get bar_date'; then
    pass "bar answers (bar_date $(say tohru 'get bar_date'))"
fi
settle
shot 01-bar
cmp -s "$work/00-empty.ppm" "$work/01-bar.ppm" && fail "bar draws (screen unchanged)" || pass "bar draws"

# A container has no logind session or systemd user manager; everything else doctor requires must pass.
container_only='^(environment\.XDG_SESSION_ID|systemd-user|logind)$'
code=0
tohru doctor --json > "$out/doctor.json" 2> "$out/doctor.log" || code=$?
if ! jq -e .checks "$out/doctor.json" > /dev/null 2>&1; then
    fail "tohru doctor --json (exit $code): $(tr '\n' ' ' < "$out/doctor.log" | cut -c1-300)"
else
    jq -r '.checks[] | select(.required and .state != "ok") | "\(.name) \(.state)"' "$out/doctor.json" > "$work/doctor-failed"
    unexpected=$(awk -v re="$container_only" '$1 !~ re' "$work/doctor-failed" | tr '\n' ' ')
    if [[ $code -le 1 && -z $unexpected ]]; then
        pass "tohru doctor: every required check passes apart from the session manager ($(awk '{print $1}' "$work/doctor-failed" | tr '\n' ' '))"
    else
        fail "tohru doctor exit $code, failing: $unexpected"
    fi
fi

# widget LABEL TARGET FACT OPEN CLOSE: the fact must turn true and the screen change from a
# fresh baseline, then the fact must turn false again.
step=10
widget() {
    local label=$1 target=$2 fact=$3 open=$4 close=$5
    settle
    grim -t ppm -o "$output" "$work/base.ppm"
    # shellcheck disable=SC2086
    $open >> "$out/cli.log" 2>&1 || { fail "$label: $open"; return; }
    if wait_for "$label opens ($target $fact)" 15 is "$target" "$fact" true &&
        wait_for "$label shows (screen unchanged)" 10 changed; then
        pass "$label shows"
    fi
    shot "$step-$label"
    if [[ -n $close ]]; then
        # shellcheck disable=SC2086
        $close >> "$out/cli.log" 2>&1
        wait_for "$label closes ($target $fact)" 15 closed "$target" "$fact" && pass "$label closes"
    fi
    step=$((step + 1))
}
for name in sound calendar network media bluetooth wallpaper tray info about; do
    case $name in
        calendar) fact=cal_open ;;
        network) fact=net_open ;;
        bluetooth) fact=bt_open ;;
        wallpaper) fact=wall_open ;;
        info|about) fact=${name}_visible ;;
        *) fact=${name}_open ;;
    esac
    widget "panel-$name" tohru "$fact" "tohru panel open $name" "tohru panel close"
done
widget notification-center tohru-notifications center_open "tohru notifications open" "tohru notifications close"
if command -v notify-send >/dev/null; then
    widget toast tohru-notifications toasts_open "notify-send -a tohru-ci Tohru-CI A-test-notification" ""
    wait_for "toast expires" 20 is tohru-notifications toasts_open false
fi

widget launcher tohru-launcher launcher_visible "tohru launcher open" ""
# The query is read back over IPC, so a blinking caret cannot pass or fail this. Keyboard
# focus arrives a moment after the launcher maps, so the first letter is retried until it lands.
# A slow software renderer can lose the first focus and close the launcher, so it is reopened.
for _ in $(seq 20); do
    if ! is tohru-launcher launcher_visible true; then
        log "note: the launcher closed before taking text; reopening"
        tohru launcher open >> "$out/cli.log" 2>&1
        wait_for_quietly 15 is tohru-launcher launcher_visible true
    fi
    is tohru-launcher launcher_query "" || { wtype -k Escape; wait_for_quietly 2 is tohru-launcher launcher_query ""; }
    wtype t
    wait_for_quietly 1 is tohru-launcher launcher_query t && break
done
wtype erm
wait_for "launcher takes typed text" 10 is tohru-launcher launcher_query term && pass "launcher takes typed text"
shot "$step-launcher-typed"; step=$((step + 1))
wtype -k Escape
wait_for "Escape clears the query" 10 is tohru-launcher launcher_query "" && pass "Escape clears the query"
wtype -k Escape
wait_for "Escape closes the launcher" 10 is tohru-launcher launcher_visible false && pass "Escape closes the launcher"

widget session-menu tohru-session open "tohru session open" "tohru session close"
widget assistant tohru ai_open "tohru assistant open" "tohru assistant close"
widget settings tohru-settings settings_open "tohru settings open" "tohru settings close"

# Real input: click the clock and expect the calendar to open.
# The clock is the rightmost text on the bar: find its last bright pixel on the bar's middle row.
settle
clock_end=$(grim -g "0,15 ${width}x1" -t ppm - | tail -c $((width * 3)) | od -An -v -tu1 -w3 |
    awk '$1 > 170 && $2 > 170 && $3 > 170 { x = NR - 1 } END { print x + 0 }')
if ((clock_end > width / 2)); then
    x=$((clock_end - 25))
    pointer move "$x" 15
    pointer click "$x" 15
    wait_for "pointer click on the clock (x=$x) opens the calendar" 10 is tohru cal_open true &&
        pass "pointer click on the clock (x=$x) opens the calendar"
    shot "$step-clock-click"
    wtype -k Escape
    wait_for "Escape closes the calendar" 10 is tohru cal_open false && pass "Escape closes the calendar"
    step=$((step + 1))
else
    fail "found the clock on the bar (rightmost bright pixel at $clock_end)"
fi

pointer move $((width / 2)) $((height / 2))
log "staying up for ${stay}s"
sleep "$stay"
for name in "${!processes[@]}"; do
    kill -0 "${processes[$name]}" 2>/dev/null && pass "$name still running after the run" ||
        fail "$name exited early: $(tail -n 5 "$out/$name.log" | tr '\n' ' ')"
done
shot 99-end

kill -INT "$recorder" 2>/dev/null
wait "$recorder" 2>/dev/null
[[ -s $out/session.mp4 ]] && pass "recorded session.mp4" || fail "recorded session.mp4"
[[ -z ${POINTER[1]:-} ]] || { echo quit >&"${POINTER[1]}"; } 2>/dev/null || true
if ((failed)); then log RESULT: FAILED; else log RESULT: PASSED; fi
exit "$failed"
