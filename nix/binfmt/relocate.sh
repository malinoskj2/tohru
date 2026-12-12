#!/bin/sh
# For kernels without the tohru_origin binfmt handler (older than 7.3, or not
# registered): points every bundled command at this tree's loader by absolute
# path. No root needed. Run it again after moving the tree; --undo restores the
# $ORIGIN form the handler uses.
set -eu
root=$(cd -- "$(dirname -- "$0")" && pwd -P)
loader=$(cd "$root/lib" && ls ld-linux-*.so.* | head -n 1)
[ -n "$loader" ] || { printf 'relocate: no loader in %s/lib\n' "$root" >&2; exit 1; }
target=$root/lib/$loader
case ${1:-} in
    --undo) target="\$ORIGIN/../lib/$loader" ;;
    '') ;;
    *) printf 'Usage: %s [--undo]\n' "$0" >&2; exit 2 ;;
esac
count=0
for program in "$root"/bin/*; do
    [ -f "$program" ] && [ "$(head -c 4 "$program" | tail -c 3)" = ELF ] || continue
    "$root/lib/$loader" --library-path "$root/lib" "$root/libexec/patchelf" \
        --set-interpreter "$target" "$program"
    count=$((count + 1))
done
printf 'relocate: %s commands now use %s\n' "$count" "$target"
