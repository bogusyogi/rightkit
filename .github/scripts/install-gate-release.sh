#!/usr/bin/env bash
set -euo pipefail

version="${RK_GATE_VERSION:-0.6.47}"
export RK_GATE_VERSION="$version"
case "${RUNNER_OS}/${RUNNER_ARCH:-X64}" in
  Linux/X64) archive="rustright-${version}-linux-x86_64.tar.gz"
    digest=0436f39ea5133e4dd440c1a8098968eb22a5b92a535bffd4a8deec0f02f22939 ;;
  Linux/ARM64) archive="rustright-${version}-linux-arm64.tar.gz"
    digest=b75f3877fe3a9a62cef1550581c5a25582a2dc5d81b1fba63a84c94428bbc789 ;;
  macOS/X64) archive="rustright-${version}-macos-x86_64.tar.gz"
    digest=59d32e310e0fbf47bbe98feddaf8f43eba5fcca5d61396fc52d92f6419be3c27 ;;
  macOS/ARM64) archive="rustright-${version}-macos-arm64.tar.gz"
    digest=fb4739eb9e22d393d5489c688d6e3718c5386da6bc99a07da5cd5098e6450d45 ;;
  Windows/X64) archive="rustright-${version}-windows-x86_64.zip"
    digest=353b0945b9d1b38ff4a771d1d296630026f1eb17674bfa23f907d07b7639345c ;;
  *) echo "unsupported runner: ${RUNNER_OS}/${RUNNER_ARCH:-X64}" >&2; exit 2 ;;
esac

base="https://github.com/bogusyogi/rustright/releases/download/v${version}"
mkdir -p "$RUNNER_TEMP/gate-bin" "$RUNNER_TEMP/gate-release"
archive_path="$RUNNER_TEMP/gate-release/$archive"
verify() {
  node -e 'const fs = require("fs"), crypto = require("crypto");
    const hash = crypto.createHash("sha256").update(fs.readFileSync(process.argv[1])).digest("hex");
    if (hash !== process.argv[2]) process.exit(1)' "$archive_path" "$digest"
}
if [[ ! -f "$archive_path" ]] || ! verify; then
  curl --fail --location --retry 3 --silent --show-error "$base/$archive" -o "$archive_path"
  verify || { echo "Gate release checksum mismatch" >&2; exit 1; }
fi
unpacked=$(mktemp -d "$RUNNER_TEMP/gate-unpack.XXXXXXXX")
if [[ "$archive" == *.zip ]]; then
  # Use Windows' bsdtar explicitly. Git Bash may lack unzip or ship GNU tar.
  "$(cygpath -u "$SYSTEMROOT")/System32/tar.exe" -xf "$archive_path" -C "$unpacked"
else
  mkdir -p "$unpacked"
  tar -xzf "$archive_path" -C "$unpacked"
fi
if [[ "$RUNNER_OS" == Windows ]]; then
  cp "$unpacked/bin/gate.exe" "$RUNNER_TEMP/gate-bin/gate.exe"
else
  cp "$unpacked/bin/gate" "$RUNNER_TEMP/gate-bin/gate"
  chmod 755 "$RUNNER_TEMP/gate-bin/gate"
fi
exe=""; [[ "$RUNNER_OS" == Windows ]] && exe=".exe"
test -x "$RUNNER_TEMP/gate-bin/gate$exe"
"$RUNNER_TEMP/gate-bin/gate$exe" version --json | node -e 'let x="";process.stdin.on("data",d=>x+=d).on("end",()=>{let v=JSON.parse(x);if(v.commit!=="9b43dfe8dcfd1fb12f24322193d1719144df9912"||v.version!==process.env.RK_GATE_VERSION||v.status!=="complete")process.exit(1)})'
