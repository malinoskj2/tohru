#!/usr/bin/env bash
# Usage: make-launchers.sh ROOT LOADER
# Gives each ELF command in ROOT/libexec a bin/ launcher that runs it through the bundled loader.
set -euo pipefail
root=$1
loader=$2
for program in "$root"/libexec/*; do
    name=${program##*/}
    cat > "$root/bin/$name" <<LAUNCHER
#!/bin/sh
here=\$(cd -- "\$(dirname -- "\$0")" && pwd -P)
TOHRU_BIN_DIR=\${TOHRU_BIN_DIR:-\$here}
export TOHRU_BIN_DIR
exec "\$here/../lib/$loader" --argv0 "\$0" "\$here/../libexec/$name" "\$@"
LAUNCHER
    chmod 755 "$root/bin/$name"
done
