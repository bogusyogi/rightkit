#!/usr/bin/env bash
set -euo pipefail

version="${RK_GATE_VERSION:-0.6.46}"
export RK_GATE_VERSION="$version"
case "${RUNNER_OS}/${RUNNER_ARCH:-X64}" in
  Linux/X64) archive="rustright-${version}-linux-x86_64.tar.gz"
    digest=b4fedd4832d442b340fa7b2638d072f410be73bc069142e5f7453de16dfcd1b4 ;;
  Linux/ARM64) archive="rustright-${version}-linux-arm64.tar.gz"
    digest=5b55eb3101082392d7469fac9ca1bf42a1d8ff410b06b7527bdd22e501162d28 ;;
  macOS/X64) archive="rustright-${version}-macos-x86_64.tar.gz"
    digest=f472bbccd29800774ac2b07fb03b1e2cbf151c128c62e25c9eb335bdaf51af27 ;;
  macOS/ARM64) archive="rustright-${version}-macos-arm64.tar.gz"
    digest=f34b8b9fbb456dd1baea772cd1c663943f0a15999e451e196d34bf912a336e9e ;;
  Windows/X64) archive="rustright-${version}-windows-x86_64.zip"
    digest=6d45be6cb585102c3154f3d2a53a76faf7e50cd760d88c6c0e09472d6ab2a087 ;;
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
"$RUNNER_TEMP/gate-bin/gate$exe" version --json | node -e 'let x="";process.stdin.on("data",d=>x+=d).on("end",()=>{let v=JSON.parse(x);if(v.commit!=="cfd3ef9950da620c30eb4f90e506aaf897c67b54"||v.version!==process.env.RK_GATE_VERSION||v.status!=="complete")process.exit(1)})'
