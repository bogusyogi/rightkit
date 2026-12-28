#!/bin/bash
# One command that prepares a fresh Linux box (cloud VM, container, WSL2) to compile RightKit crates through the gate:
#   bash scripts/linux-cloud-setup.sh
# then:
#   gate build . --workspace <id>...
#
# Every step below is one that a real run on WSL2 (Ubuntu 24.04, 2026-11-10, commit 09aaf01e1) needed before the gate went green.
# Needs: bash, curl, tar, xz, git, apt-get, a C toolchain (build-essential), and this checkout. Downloads are pinned by sha256 and refused otherwise.
set -euo pipefail

NODE_VERSION="26.15.0"
REPO="$(cd "$(dirname "$0")/.." && pwd)"
DATA="${XDG_STATE_HOME:-$HOME/.local/state}/rightkit"

[ "$#" = 0 ] || { echo "usage: $0" >&2; exit 2; }

# 0. System libraries the Tauri crates link against (rightkit-tauri-shell, rightkit-qa, the WebView consumer): without them
# gdk-sys, pango-sys, atk-sys and gdk-pixbuf-sys fail their build scripts. The list is the one CI installs.
SYSTEM_PACKAGES="pkg-config libglib2.0-dev libgtk-3-dev libwebkit2gtk-4.1-dev libjavascriptcoregtk-4.1-dev libsoup-3.0-dev libayatana-appindicator3-dev librsvg2-dev libxdo-dev"
MISSING_PACKAGES=""
for p in $SYSTEM_PACKAGES; do dpkg -s "$p" >/dev/null 2>&1 || MISSING_PACKAGES="$MISSING_PACKAGES $p"; done
if [ -n "$MISSING_PACKAGES" ]; then
  SUDO=""; [ "$(id -u)" = "0" ] || SUDO="sudo"
  $SUDO apt-get update -qq
  # shellcheck disable=SC2086
  DEBIAN_FRONTEND=noninteractive $SUDO apt-get install -y -qq --no-install-recommends $MISSING_PACKAGES
fi

# 1. Node, through nvm, when the pinned version is not installed.
export NVM_DIR="${NVM_DIR:-$HOME/.nvm}"
if [ ! -x "$NVM_DIR/versions/node/$NODE_VERSION/bin/node" ]; then
  if [ ! -s "$NVM_DIR/nvm.sh" ]; then
    curl -fsSL -o /tmp/nvm-install.sh https://raw.githubusercontent.com/nvm-sh/nvm/v0.40.3/install.sh
    echo "2d8359a64a3cb07c02389ad88ceecd43f2fa469c06104f92f98df5b6f315275f  /tmp/nvm-install.sh" | sha256sum -c - >/dev/null
    PROFILE=/dev/null bash /tmp/nvm-install.sh
  fi
  # shellcheck disable=SC1091
  . "$NVM_DIR/nvm.sh"
  nvm install "$NODE_VERSION"
fi
export PATH="$NVM_DIR/versions/node/$NODE_VERSION/bin:$HOME/.cargo/bin:$PATH"

# 2. pnpm, and one install for an empty checkout. The pinned pnpm is installed into the pinned Node itself: checked from / so another
# pnpm on PATH that delegates by the repo's packageManager field does not pass for it.
PNPM_VERSION="$(node -e 'console.log(/^pnpm@(\d+\.\d+\.\d+)/.exec(JSON.parse(require("fs").readFileSync(process.argv[1], "utf8")).packageManager)[1])' "$REPO/package.json")"
[ "$(cd / && pnpm --version 2>/dev/null || true)" = "$PNPM_VERSION" ] || npm install -g "pnpm@$PNPM_VERSION"
if [ ! -d "$REPO/node_modules/smol-toml" ]; then
  (cd "$REPO" && pnpm install --frozen-lockfile)
fi

# 2b. rustup with the toolchain and components of rust-toolchain.toml.
if ! command -v rustup >/dev/null; then
  curl --proto '=https' --tlsv1.2 -fsSL https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain none
fi
(cd "$REPO" && rustup toolchain install --profile minimal)

# 3. The other operating systems' targets: the gate lints every crate for macOS and Windows from Linux.
cd "$REPO" && rustup target add aarch64-apple-darwin x86_64-pc-windows-msvc x86_64-pc-windows-gnu

# 4. The zig C toolchain the cross-target lint needs for crates with C code.
node "$REPO/scripts/ci/provision-zig.mjs" "$DATA/zig"

echo "linux-cloud-setup: done. Put $NVM_DIR/versions/node/$NODE_VERSION/bin and $HOME/.cargo/bin on PATH, then run the gate."
