#!/usr/bin/env bash
# Installs what packaging/debian/build.sh needs on Debian or Ubuntu, as root.
# Rust comes from rustup: Debian's rustc is older than the 1.90 Pleamar's locked crates need.
set -euo pipefail
toolchain=${RUST_TOOLCHAIN:-1.90.0}
export DEBIAN_FRONTEND=noninteractive
apt-get update
apt-get install -y --no-install-recommends \
    build-essential pkg-config dpkg-dev ca-certificates curl git file \
    libfontconfig-dev libwayland-dev libxkbcommon-dev libpam0g-dev libffi-dev
if ! command -v cargo >/dev/null; then
    curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs |
        sh -s -- -y --profile minimal --default-toolchain "$toolchain"
fi
