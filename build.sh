#!/usr/bin/env bash
set -euo pipefail
usage() {
    cat <<'HELP'
Usage: ./build.sh [--reprepare]
       ./build.sh install --destdir DIR [--prefix /usr]

Without a command, builds the patched Pleamar runtime and the desktop/ helpers
in place, so this checkout's bin/ runs as it is: put bin/ on PATH and run
tohru doctor. --reprepare discards .tmp/pleamar-runtime and prepares it again.

install copies an already built checkout into DIR/PREFIX/lib/tohru and links
its commands into DIR/PREFIX/bin, the layout the distribution packages use.
HELP
}
root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
runtime_tree=$root/.tmp/pleamar-runtime
runtime_bin=${CARGO_TARGET_DIR:-$runtime_tree/target}/release/pleamar
desktop_target=${CARGO_TARGET_DIR:-$root/desktop/target}/release
fail() { printf 'build.sh: %s\n' "$1" >&2; exit 2; }

native_commands() {
    local link
    for link in "$root"/bin/*; do
        [[ -L $link && $(readlink -- "$link") == tohru-native ]] && basename -- "$link"
    done
}

build() {
    local reprepare=0
    while (($#)); do
        case $1 in
            --reprepare) reprepare=1 ;;
            -h|--help) usage; exit 0 ;;
            *) fail "unknown argument: $1" ;;
        esac
        shift
    done
    local tool
    for tool in cargo cc c++ pkg-config curl git tar base64 sha256sum; do
        command -v "$tool" >/dev/null || fail "$tool is not on PATH (see docs/install.md#from-source)"
    done
    for tool in fontconfig wayland-client xkbcommon libffi; do
        pkg-config --exists "$tool" || fail "missing the $tool development files (pkg-config $tool)"
    done
    if ((reprepare)); then rm -rf -- "$runtime_tree"; fi
    [[ -d $runtime_tree ]] || "$root/runtime/pleamar/prepare.sh" "$runtime_tree"
    cargo build --release --locked --manifest-path "$runtime_tree/Cargo.toml" --bin pleamar
    cargo build --release --locked --manifest-path "$root/desktop/Cargo.toml"
    if [[ -n ${CARGO_TARGET_DIR:-} ]]; then
        ln -sfn -- "$(cd -- "$CARGO_TARGET_DIR" && pwd)/release/pleamar" "$root/bin/pleamar"
    else
        ln -sfn -- "../.tmp/pleamar-runtime/target/release/pleamar" "$root/bin/pleamar"
    fi
    cat <<DONE

Built. To run from this checkout:
  export PATH="$root/bin:\$PATH"
  tohru doctor
  tohru-run &
See docs/install.md for starting it with your session.
DONE
}

install_tree() {
    local destdir='' prefix=/usr
    while (($#)); do
        case $1 in
            --destdir) destdir=${2:?}; shift ;;
            --prefix) prefix=${2:?}; shift ;;
            -h|--help) usage; exit 0 ;;
            *) fail "unknown argument: $1" ;;
        esac
        shift
    done
    [[ -n $destdir ]] || fail 'install needs --destdir'
    [[ $prefix == /* ]] || fail '--prefix must be absolute'
    [[ -x $runtime_bin ]] || fail "run ./build.sh first: $runtime_bin is missing"
    local lib=$destdir$prefix/lib/tohru name
    mkdir -p -- "$lib/bin" "$destdir$prefix/bin" "$lib/licenses/pleamar"
    for name in "$root"/bin/*; do
        name=$(basename -- "$name")
        case $name in pleamar|tohru-native|tohru-dev|tohru-voice-qwen3-worker) continue ;; esac
        [[ -L $root/bin/$name ]] && continue
        install -m 755 -- "$root/bin/$name" "$lib/bin/$name"
    done
    while read -r name; do
        [[ -x $desktop_target/$name ]] || fail "run ./build.sh first: $desktop_target/$name is missing"
        install -m 755 -- "$desktop_target/$name" "$lib/bin/$name"
    done < <(native_commands)
    install -m 755 -- "$runtime_bin" "$lib/bin/pleamar"
    cp -a -- "$root/shell" "$root/share" "$root/docs" "$lib/"
    install -m 644 -- "$root/LICENSE" "$lib/LICENSE"
    install -m 644 -- "$root/VERSION" "$lib/VERSION"
    install -m 644 -- "$runtime_tree/LICENSE" "$runtime_tree/THIRD-PARTY.md" "$lib/licenses/pleamar/"
    for name in "$lib"/bin/*; do
        name=$(basename -- "$name")
        [[ $name == pleamar ]] && continue
        ln -sfn -- "../lib/tohru/bin/$name" "$destdir$prefix/bin/$name"
    done
}

case ${1:-} in
    install) shift; install_tree "$@" ;;
    -h|--help|help) usage ;;
    *) build "$@" ;;
esac
