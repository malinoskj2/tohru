#!/bin/sh
# Registers the tohru_origin binfmt_misc handler, which runs ELF commands whose
# interpreter is "$ORIGIN/..." with the loader beside them. Needs Linux 7.3+ built
# with CONFIG_BINFMT_MISC_BPF, and root once.
#
#   sudo ./install.sh            copy the handler to /usr/local/lib/tohru-origin and
#                                register it now and at every boot (systemd)
#   sudo ./install.sh --no-boot  register it until the next reboot only
#   ./install.sh status          show whether it is registered (no root needed)
#   sudo ./install.sh uninstall  unregister it and remove the boot files and the copy
#
# At boot a unit loads and pins the BPF program and registers the entry before
# systemd-binfmt, which registers it again from /etc/binfmt.d/tohru-origin.conf. TOHRU_ORIGIN_UNIT_DIR
# and TOHRU_ORIGIN_BINFMT_DIR replace /etc/systemd/system and /etc/binfmt.d.
set -eu
name=tohru-origin
handler=tohru_origin
home=/usr/local/lib/tohru-origin
unit_dir=${TOHRU_ORIGIN_UNIT_DIR:-/etc/systemd/system}
unit=$unit_dir/tohru-origin-binfmt.service
wants=$unit_dir/sysinit.target.wants/tohru-origin-binfmt.service
conf=${TOHRU_ORIGIN_BINFMT_DIR:-/etc/binfmt.d}/tohru-origin.conf
entry=":$name:B::::$handler:"
pin=/sys/fs/bpf/tohru_origin
binfmt=/proc/sys/fs/binfmt_misc

say() { printf 'tohru-origin: %s\n' "$*" >&2; }
die() { say "$*"; exit 1; }

need_root() { [ "$(id -u)" = 0 ] || die "run this as root (sudo $0 $*)"; }

kernel_ok() {
    major=$(uname -r | cut -d. -f1)
    minor=$(uname -r | cut -d. -f2 | sed 's/[^0-9].*//')
    [ "$major" -gt 7 ] || { [ "$major" -eq 7 ] && [ "$minor" -ge 3 ]; }
}

mounts() {
    mountpoint -q /sys/fs/bpf 2>/dev/null || mount -t bpf bpf /sys/fs/bpf
    [ -e "$binfmt/register" ] || mount -t binfmt_misc binfmt_misc "$binfmt"
}

unregister() {
    [ ! -e "$binfmt/$name" ] || printf -- '-1\n' > "$binfmt/$name"
}

# Loads the installed program afresh and pins it; an entry left from an older load is dropped first.
load() {
    need_root load
    kernel_ok || die "Linux $(uname -r) is older than 7.3; use ../relocate instead"
    [ -r /sys/kernel/btf/vmlinux ] || die "the kernel has no BTF (/sys/kernel/btf/vmlinux); CONFIG_DEBUG_INFO_BTF is needed"
    mounts
    unregister
    rm -f "$pin"
    "$home/lib/$(cat "$home/loader")" --library-path "$home/lib" \
        "$home/tohru-origin-load" "$home/tohru-origin.bpf.o" "$pin"
}

register() {
    [ -e "$binfmt/$name" ] && return 0
    printf '%s\n' "$entry" > "$binfmt/register" ||
        die "binfmt_misc refused the entry; the kernel needs CONFIG_BINFMT_MISC_BPF"
}

start() {
    load
    register
    say "registered"
}

stop() {
    need_root stop
    unregister
    rm -f "$pin"
    say "unregistered"
}

status() {
    if [ -r "$binfmt/$name" ]; then
        printf '%s: ' "$binfmt/$name"
        cat "$binfmt/$name"
        grep -qx enabled "$binfmt/$name"
    else
        say "not registered ($binfmt/$name is missing)"
        return 1
    fi
}

install_copy() {
    need_root install
    here=$(cd -- "$(dirname -- "$0")" && pwd -P)
    tree=$(dirname -- "$here")
    loader=$(cd "$tree/lib" && find . -maxdepth 1 -name 'ld-linux-*.so.*' | sed 's|^\./||' | head -n 1)
    [ -n "$loader" ] || die "no bundled loader in $tree/lib"
    kernel_ok || die "Linux $(uname -r) is older than 7.3; use $tree/relocate instead"
    # A root-owned copy, so the boot unit never runs files a user can rewrite.
    rm -rf "$home.new"
    mkdir -p "$home.new/lib"
    for library in "$tree"/lib/*; do
        cp -L "$library" "$home.new/lib/"
    done
    cp "$tree/libexec/tohru-origin-load" "$here/tohru-origin.bpf.o" "$home.new/"
    cp "$here/install.sh" "$home.new/tohru-origin-binfmt"
    printf '%s\n' "$loader" > "$home.new/loader"
    chown -R 0:0 "$home.new"
    chmod -R go-w "$home.new"
    rm -rf "$home"
    mv "$home.new" "$home"
}

install_boot() {
    command -v systemctl >/dev/null || { say "no systemd: run '$home/tohru-origin-binfmt start' at boot yourself"; return 1; }
    mkdir -p "$(dirname -- "$conf")" "$(dirname -- "$wants")"
    printf '%s\n' "$entry" > "$conf"
    cat > "$unit" <<UNIT
[Unit]
Description=Load the Tohru \$ORIGIN interpreter handler for binfmt_misc
DefaultDependencies=no
After=local-fs.target sys-fs-bpf.mount
Before=sysinit.target systemd-binfmt.service
ConditionKernelVersion=>=7.3

[Service]
Type=oneshot
RemainAfterExit=yes
ExecStart=$home/tohru-origin-binfmt start
ExecStop=$home/tohru-origin-binfmt stop

[Install]
WantedBy=sysinit.target
UNIT
    ln -sfn ../tohru-origin-binfmt.service "$wants"
    systemctl daemon-reload
}

case ${1:-install} in
    install|--no-boot)
        install_copy
        if [ "${1:-}" != --no-boot ] && install_boot; then
            systemctl restart tohru-origin-binfmt.service
            register
            say "registered, and again at every boot"
        else
            "$home/tohru-origin-binfmt" start
        fi
        status
        ;;
    load) load ;;
    start) start ;;
    stop) stop ;;
    status) status ;;
    uninstall)
        need_root uninstall
        if [ -e "$unit" ]; then
            systemctl stop tohru-origin-binfmt.service >/dev/null 2>&1 || true
            rm -f "$unit" "$wants"
            systemctl daemon-reload
        fi
        rm -f "$conf"
        stop
        rm -rf "$home"
        ;;
    *) sed -n '2,15p' "$0" >&2; exit 2 ;;
esac
