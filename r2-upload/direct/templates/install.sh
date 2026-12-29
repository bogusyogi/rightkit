#!/bin/sh
# rightkit-direct-bootstrap-posix:v1
# generated contract: generator=rightkit-direct-bootstrap-posix contractSha256-bound
set -eu
# shellcheck disable=SC2034 # the contract this installer was made from; nothing below reads it
CONTRACT_B64='@@CONTRACT@@'
PRODUCT='@@PRODUCT@@'
REPOSITORY='@@REPOSITORY@@'
BOOTSTRAP_VERSION='@@BOOTSTRAP@@'
INSTALL_SUBDIR='@@ROOT@@'
DEFAULT_EXEC_PATH='@@PROGRAM@@'
MACOS_TEAM_ID='@@TEAM@@'
# shellcheck disable=SC2124 # the name is filled in when the installer is made
VERSION="${@@VARIABLE@@_VERSION:-}"
ROOT_ARG=""
ALLOW_DOWNGRADE=0
NON_INTERACTIVE=0
NO_POST_SWAP=0
MANIFEST_SHA256="${RIGHTKIT_MANIFEST_SHA256:-}"
rk_die() { printf "%s: %s\n" "$PRODUCT" "$1" >&2; exit 1; }
while [ $# -gt 0 ]; do
  case "$1" in
    --version) [ $# -ge 2 ] || rk_die "--version requires a value"; VERSION="$2"; shift 2 ;;
    --root) [ $# -ge 2 ] || rk_die "--root requires a value"; ROOT_ARG="$2"; shift 2 ;;
    --manifest-sha256) [ $# -ge 2 ] || rk_die "--manifest-sha256 requires a value"; MANIFEST_SHA256="$2"; shift 2 ;;
    --allow-downgrade) ALLOW_DOWNGRADE=1; shift ;;
    --non-interactive) NON_INTERACTIVE=1; shift ;;
    --no-post-swap) NO_POST_SWAP=1; shift ;;
    -h|--help) printf "Usage: install.sh [--version X.Y.Z] [--root DIR] [--allow-downgrade] [--non-interactive] [--no-post-swap] [--manifest-sha256 HEX]%s\n" ''; exit 0 ;;
    *) rk_die "Unknown argument: $1" ;;
  esac
done
if [ "$NON_INTERACTIVE" -eq 1 ]; then export RIGHTKIT_NON_INTERACTIVE=1; fi
rk_sha256() {
  if command -v sha256sum >/dev/null 2>&1; then sha256sum "$1" | awk '{print tolower($1)}'
  elif command -v shasum >/dev/null 2>&1; then shasum -a 256 "$1" | awk '{print tolower($1)}'
  else rk_die "sha256sum or shasum is required"; fi
}
rk_semver_valid() { printf "%s" "$1" | awk '/^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$/ { ok=1 } END { exit ok ? 0 : 1 }'; }
rk_semver_lt() { awk -v a="$1" -v b="$2" 'BEGIN { split(a,pa,"."); split(b,pb,"."); for (i=1;i<=3;i++) { va=pa[i]+0; vb=pb[i]+0; if (va<vb) exit 0; if (va>vb) exit 1 } exit 1 }'; }
rk_json() { _m="$1"; _f="$2"; _a="$3"; _b="${4:-}"; _p="${5:-}"; awk -v mode="$_m" -v key="$_a" -v parent="$_a" -v target="$_a" -v subkey="$_b" -v pred="$_p" 'function skip_ws() {
  while (pos <= n) {
    c = substr(doc, pos, 1)
    if (c == " " || c == "\t" || c == "\r" || c == "\n") pos++
    else break
  }
}
function read_str(    out, ch, esc) {
  if (substr(doc, pos, 1) != "\"") { err = 1; return "" }
  pos++
  out = ""
  while (pos <= n) {
    ch = substr(doc, pos, 1)
    if (ch == "\"") { pos++; return out }
    if (ch == "\\") {
      pos++
      if (pos > n) { err = 1; return "" }
      esc = substr(doc, pos, 1)
      if (esc == "\"" || esc == "\\" || esc == "/") out = out esc
      else if (esc == "n") out = out "\n"
      else if (esc == "r") out = out "\r"
      else if (esc == "t") out = out "\t"
      else out = out esc
      pos++
    } else {
      out = out ch
      pos++
    }
  }
  err = 1
  return ""
}
function read_bare(    start, ch) {
  skip_ws()
  start = pos
  while (pos <= n) {
    ch = substr(doc, pos, 1)
    if (ch == "," || ch == "}" || ch == "]" || ch == " " || ch == "\t" || ch == "\r" || ch == "\n") break
    pos++
  }
  return substr(doc, start, pos - start)
}
function skip_val(    ch) {
  skip_ws()
  ch = substr(doc, pos, 1)
  if (ch == "\"") { read_str(); return }
  if (ch == "{") {
    pos++; skip_ws()
    if (substr(doc, pos, 1) == "}") { pos++; return }
    while (pos <= n && !err) {
      skip_ws(); read_str(); skip_ws()
      if (substr(doc, pos, 1) != ":") { err = 1; return }
      pos++; skip_val(); skip_ws()
      ch = substr(doc, pos, 1)
      if (ch == ",") { pos++; continue }
      if (ch == "}") { pos++; return }
      err = 1; return
    }
    return
  }
  if (ch == "[") {
    pos++; skip_ws()
    if (substr(doc, pos, 1) == "]") { pos++; return }
    while (pos <= n && !err) {
      skip_val(); skip_ws()
      ch = substr(doc, pos, 1)
      if (ch == ",") { pos++; continue }
      if (ch == "]") { pos++; return }
      err = 1; return
    }
    return
  }
  read_bare()
}
function nav_path(jpath,    nseg, segs, si, seg, ch, k, idx, ai, found) {
  nseg = split(jpath, segs, ".")
  for (si = 1; si <= nseg; si++) {
    seg = segs[si]
    skip_ws()
    ch = substr(doc, pos, 1)
    if (ch == "{") {
      pos++; skip_ws(); found = 0
      while (pos <= n && !err) {
        skip_ws()
        if (substr(doc, pos, 1) == "}") break
        k = read_str(); skip_ws()
        if (substr(doc, pos, 1) != ":") { err = 1; return 0 }
        pos++; skip_ws()
        if (k == seg) { found = 1; break }
        skip_val(); skip_ws()
        if (substr(doc, pos, 1) == ",") pos++
      }
      if (!found || err) return 0
    } else if (ch == "[" && seg ~ /^[0-9]+$/) {
      idx = seg + 0
      pos++; skip_ws(); ai = 0; found = 0
      if (substr(doc, pos, 1) == "]") return 0
      while (pos <= n && !err) {
        skip_ws()
        if (ai == idx) { found = 1; break }
        skip_val(); skip_ws()
        ai++
        if (substr(doc, pos, 1) == ",") { pos++; continue }
        break
      }
      if (!found || err) return 0
    } else {
      return 0
    }
  }
  return 1
}
{ doc = doc $0 "\n" }
END {
  n = length(doc); pos = 1; err = 0
  skip_ws()
  if (mode == "health") {
    expect = ENVIRON["RK_EXPECT"]
    if (!nav_path(key)) exit 1
    skip_ws()
    ch = substr(doc, pos, 1)
    if (pred == "equals") {
      if (ch != "\"") exit 1
      v = read_str(); if (err) exit 1
      exit (v == expect) ? 0 : 1
    }
    if (pred == "equals_raw") {
      if (ch == "\"") exit 1
      v = read_bare(); if (err) exit 1
      exit (v == expect) ? 0 : 1
    }
    if (pred == "nonempty") {
      if (ch == "\"") {
        v = read_str(); if (err) exit 1
        gsub(/^[ \t\r\n]+|[ \t\r\n]+$/, "", v)
        exit (length(v) > 0) ? 0 : 1
      }
      if (ch == "{" || ch == "[") exit 0
      v = read_bare(); if (err) exit 1
      exit (v != "" && v != "null") ? 0 : 1
    }
    if (pred == "minCount") {
      if (ch != "[") exit 1
      pos++; skip_ws(); cnt = 0
      if (substr(doc, pos, 1) != "]") {
        while (pos <= n && !err) {
          skip_val(); skip_ws(); cnt++
          if (substr(doc, pos, 1) == ",") { pos++; continue }
          if (substr(doc, pos, 1) == "]") { pos++; break }
          exit 1
        }
      }
      if (err) exit 1
      exit (cnt >= (expect + 0)) ? 0 : 1
    }
    exit 1
  }
  if (substr(doc, pos, 1) != "{") exit 1
  pos++; skip_ws()
  if (mode == "top") {
    while (pos <= n && !err) {
      skip_ws()
      if (substr(doc, pos, 1) == "}") break
      k = read_str(); skip_ws()
      if (substr(doc, pos, 1) != ":") exit 1
      pos++; skip_ws()
      if (k == key && substr(doc, pos, 1) == "\"") {
        v = read_str(); if (err) exit 1
        printf "%s\n", v; exit 0
      }
      skip_val(); skip_ws()
      if (substr(doc, pos, 1) == ",") pos++
    }
    exit 1
  }
  if (mode == "map") {
    while (pos <= n && !err) {
      skip_ws()
      if (substr(doc, pos, 1) == "}") break
      k = read_str(); skip_ws()
      if (substr(doc, pos, 1) != ":") exit 1
      pos++; skip_ws()
      if (k == parent && substr(doc, pos, 1) == "{") {
        pos++; skip_ws()
        while (pos <= n && !err) {
          skip_ws()
          if (substr(doc, pos, 1) == "}") exit 1
          mk = read_str(); skip_ws()
          if (substr(doc, pos, 1) != ":") exit 1
          pos++; skip_ws()
          if (mk == subkey && substr(doc, pos, 1) == "\"") {
            mv = read_str(); if (err) exit 1
            printf "%s\n", mv; exit 0
          }
          skip_val(); skip_ws()
          if (substr(doc, pos, 1) == ",") pos++
        }
        exit 1
      }
      skip_val(); skip_ws()
      if (substr(doc, pos, 1) == ",") pos++
    }
    exit 1
  }
  if (mode == "asset") {
    matches = 0; found_val = ""; found_has = 0
    while (pos <= n && !err) {
      skip_ws()
      if (substr(doc, pos, 1) == "}") break
      k = read_str(); skip_ws()
      if (substr(doc, pos, 1) != ":") exit 1
      pos++; skip_ws()
      if (k == "assets" && substr(doc, pos, 1) == "[") {
        pos++; skip_ws()
        while (pos <= n && !err) {
          skip_ws()
          if (substr(doc, pos, 1) == "]") break
          if (substr(doc, pos, 1) != "{") exit 1
          pos++; skip_ws()
          delete obj
          while (pos <= n && !err) {
            skip_ws()
            if (substr(doc, pos, 1) == "}") { pos++; break }
            fk = read_str(); skip_ws()
            if (substr(doc, pos, 1) != ":") exit 1
            pos++; skip_ws()
            if (substr(doc, pos, 1) == "\"") obj[fk] = read_str()
            else skip_val()
            skip_ws()
            if (substr(doc, pos, 1) == ",") pos++
          }
          if (obj["target"] == target) {
            matches++
            if (subkey in obj) { found_val = obj[subkey]; found_has = 1 }
          }
          skip_ws()
          if (substr(doc, pos, 1) == ",") pos++
        }
        if (matches == 0) exit 1
        if (matches > 1) exit 2
        if (!found_has) exit 1
        printf "%s\n", found_val; exit 0
      }
      skip_val(); skip_ws()
      if (substr(doc, pos, 1) == ",") pos++
    }
    exit 1
  }
  exit 1
}' "$_f"; }
rk_health_check() { RK_EXPECT="$4" rk_json health "$1" "$2" "" "$3"; }
rk_expand_arg() {
  RK_VAL="$1" RK_CUR="$CURRENT" RK_ROOT="$INSTALL_ROOT" RK_VROOT="$ACTIVE_VERSION_ROOT" RK_VER="$ACTIVE_VERSION" \
  awk 'BEGIN { s=ENVIRON["RK_VAL"]; out=""; while (length(s)>0) { if (substr(s,1,9)=="{current}") { out=out ENVIRON["RK_CUR"]; s=substr(s,10) } else if (substr(s,1,13)=="{installRoot}") { out=out ENVIRON["RK_ROOT"]; s=substr(s,14) } else if (substr(s,1,13)=="{versionRoot}") { out=out ENVIRON["RK_VROOT"]; s=substr(s,14) } else if (substr(s,1,9)=="{version}") { out=out ENVIRON["RK_VER"]; s=substr(s,10) } else { out=out substr(s,1,1); s=substr(s,2) } } printf "%s", out }'
}
rk_fetch_url() {
  _url="$1"; _dest="$2"
  if [ -n "${GITHUB_TOKEN:-}" ]; then
    case "$GITHUB_TOKEN" in *"$NL"*) rk_die "Invalid GITHUB_TOKEN" ;; esac
  fi
  if command -v curl >/dev/null 2>&1; then
    if [ -n "${GITHUB_TOKEN:-}" ]; then
      _cfg="$WORK/curl-auth.cfg"
      (umask 077; _esc="$(printf "%s" "$GITHUB_TOKEN" | sed 's/\\/\\\\/g; s/"/\\"/g')"; printf 'header = "Authorization: Bearer %s"\n' "$_esc" > "$_cfg")
      curl -fsSL --connect-timeout 10 -K "$_cfg" -o "$_dest" "$_url"
    else curl -fsSL --connect-timeout 10 -o "$_dest" "$_url"; fi
  elif command -v wget >/dev/null 2>&1; then
    if [ -n "${GITHUB_TOKEN:-}" ]; then
      _cfg="$WORK/wget-auth.rc"
      (umask 077; printf 'header = Authorization: Bearer %s\n' "$GITHUB_TOKEN" > "$_cfg")
      WGETRC="$_cfg" wget -q -T 20 -O "$_dest" "$_url"
    else wget -q -T 20 -O "$_dest" "$_url"; fi
  else rk_die "curl or wget is required"; fi
}
NL='
'
rk_verify_manifest_trust() {
  command -v openssl >/dev/null 2>&1 || rk_die "openssl is required to verify release manifest signature"
  MANIFEST_SIG_PATH="$WORK/release-manifest.sig"
  rk_receive "release-manifest.sig" "$MANIFEST_SIG_PATH"
  _verified=0
@@KEYS@@  [ "$_verified" -eq 1 ] || rk_die "Release manifest signature is invalid"
  if [ -n "$MANIFEST_SHA256" ]; then
    _pin="$(printf "%s" "$MANIFEST_SHA256" | tr 'A-F' 'a-f')"
    printf "%s" "$_pin" | awk '/^[a-f0-9]{64}$/ { ok=1 } END { exit ok ? 0 : 1 }' || rk_die "Invalid --manifest-sha256 digest"
    [ "$(rk_sha256 "$MANIFEST_PATH")" = "$_pin" ] || rk_die "Release manifest checksum mismatch"
  fi
}
rk_run_preflight() { return 0; }
rk_run_post_swap() {
  _rk_exe="$1"
  set --
@@POST_SWAP_ARGS@@  "$_rk_exe" "$@"
}
rk_run_status() {
  _rk_exe="$1"
  set --
@@STATUS_ARGS@@  "$_rk_exe" "$@"
}
rk_assert_health() {
  rk_health_check "$1" 'kind' equals "$(rk_expand_arg '@@KIND@@')" || return 1
  rk_health_check "$1" 'status' equals "$(rk_expand_arg '@@STATUS@@')" || return 1
}
OS_NAME="$(uname -s)"
ARCH_NAME="$(uname -m)"
case "$OS_NAME:$ARCH_NAME" in
  Darwin:arm64|Darwin:aarch64) TARGET="macos-arm64" ;;
  Darwin:x86_64) TARGET="macos-x86_64" ;;
  Linux:x86_64|Linux:amd64) TARGET="linux-x86_64" ;;
  Linux:aarch64|Linux:arm64) TARGET="linux-arm64" ;;
  *) rk_die "Unsupported platform/architecture: $OS_NAME/$ARCH_NAME" ;;
esac
if [ -n "$ROOT_ARG" ]; then INSTALL_ROOT="$ROOT_ARG"
elif [ "$OS_NAME" = "Darwin" ]; then INSTALL_ROOT="$HOME/Library/Application Support/$INSTALL_SUBDIR"
else INSTALL_ROOT="${XDG_DATA_HOME:-$HOME/.local/share}/$INSTALL_SUBDIR"; fi
mkdir -p "$INSTALL_ROOT/versions"
INSTALL_ROOT="$(cd "$INSTALL_ROOT" && pwd -P)"
VERSIONS_DIR="$INSTALL_ROOT/versions"
CURRENT="$INSTALL_ROOT/current"
TMP_BASE="${TMPDIR:-/tmp}"
TMP_BASE="${TMP_BASE%/}"
WORK="$(mktemp -d "${TMP_BASE:-/tmp}/${PRODUCT}-install.XXXXXX")"
rk_cleanup() { if [ -n "${WORK:-}" ] && [ -d "$WORK" ]; then rm -rf "$WORK"; fi; }
trap rk_cleanup EXIT
trap 'rk_cleanup; exit 130' INT
trap 'rk_cleanup; exit 143' TERM
rk_receive() {
  _name="$1"; _dest="$2"
  case "$_name" in ""|*/*|..|.) rk_die "Invalid release file name: $_name" ;; esac
  rk_fetch_url "$RELEASE_BASE/$_name" "$_dest"
}
if [ -z "$VERSION" ]; then
  LATEST_JSON="$WORK/latest.json"
  rk_fetch_url "https://api.github.com/repos/$REPOSITORY/releases/latest" "$LATEST_JSON"
  VERSION="$(rk_json top "$LATEST_JSON" tag_name | sed 's/^v//')" || rk_die "Could not resolve latest release version"
fi
rk_semver_valid "$VERSION" || rk_die "Invalid stable release version"
RELEASE_BASE="https://github.com/$REPOSITORY/releases/download/v$VERSION"
MANIFEST_PATH="$WORK/release-manifest.json"
CHECKSUMS_PATH="$WORK/checksums.json"
rk_receive "release-manifest.json" "$MANIFEST_PATH"
rk_verify_manifest_trust
M_PRODUCT="$(rk_json top "$MANIFEST_PATH" product)" || rk_die "Release manifest missing product"
M_VERSION="$(rk_json top "$MANIFEST_PATH" version)" || rk_die "Release manifest missing version"
M_TAG="$(rk_json top "$MANIFEST_PATH" tag)" || rk_die "Release manifest missing tag"
M_MIN_BOOT="$(rk_json top "$MANIFEST_PATH" minimumBootstrapVersion)" || rk_die "Release manifest missing minimumBootstrapVersion"
M_CS_SHA="$(rk_json top "$MANIFEST_PATH" checksumsSha256)" || rk_die "Release manifest missing checksumsSha256"
[ "$M_PRODUCT" = "$PRODUCT" ] && [ "$M_VERSION" = "$VERSION" ] && [ "$M_TAG" = "v$VERSION" ] || rk_die "Release identity mismatch"
if rk_semver_lt "$BOOTSTRAP_VERSION" "$M_MIN_BOOT"; then rk_die "Bootstrap update required"; fi
PRIOR_VERSION=""
if [ -f "$CURRENT/.rightkit-release-version" ]; then PRIOR_VERSION="$(tr -d '\r\n' < "$CURRENT/.rightkit-release-version")"; fi
if [ -n "$PRIOR_VERSION" ] && rk_semver_valid "$PRIOR_VERSION" && [ "$ALLOW_DOWNGRADE" -eq 0 ] && rk_semver_lt "$VERSION" "$PRIOR_VERSION"; then
  rk_die "Downgrade requires --allow-downgrade"
fi
ASSET_NAME="$(rk_json asset "$MANIFEST_PATH" "$TARGET" name)" || rk_die "Release has no unique exact target"
ASSET_URL="$(rk_json asset "$MANIFEST_PATH" "$TARGET" url)" || rk_die "Release asset missing url"
ASSET_SHA="$(rk_json asset "$MANIFEST_PATH" "$TARGET" sha256)" || rk_die "Release asset missing sha256"
ASSET_EXE="$(rk_json asset "$MANIFEST_PATH" "$TARGET" executablePath)" || rk_die "Release asset missing executablePath"
ASSET_SIG_POLICY="$(rk_json asset "$MANIFEST_PATH" "$TARGET" nativeSignaturePolicy)" || rk_die "Release asset missing nativeSignaturePolicy"
PROV_NAME="$(rk_json asset "$MANIFEST_PATH" "$TARGET" provenanceName)" || rk_die "Release asset missing provenanceName"
PROV_URL="$(rk_json asset "$MANIFEST_PATH" "$TARGET" provenanceUrl)" || rk_die "Release asset missing provenanceUrl"
PROV_SHA="$(rk_json asset "$MANIFEST_PATH" "$TARGET" provenanceSha256)" || rk_die "Release asset missing provenanceSha256"
SBOM_NAME="$(rk_json asset "$MANIFEST_PATH" "$TARGET" sbomName)" || rk_die "Release asset missing sbomName"
SBOM_URL="$(rk_json asset "$MANIFEST_PATH" "$TARGET" sbomUrl)" || rk_die "Release asset missing sbomUrl"
SBOM_SHA="$(rk_json asset "$MANIFEST_PATH" "$TARGET" sbomSha256)" || rk_die "Release asset missing sbomSha256"
case "$ASSET_NAME" in *.tar.gz) ;; *) rk_die "POSIX release archive must be .tar.gz" ;; esac
case "$ASSET_EXE" in ""|/*|*../*|*/..|..) rk_die "Invalid executable path in manifest" ;; esac
[ "$ASSET_URL" = "$RELEASE_BASE/$ASSET_NAME" ] || rk_die "Asset URL is not exact immutable GitHub release URL"
[ "$PROV_URL" = "$RELEASE_BASE/$PROV_NAME" ] && [ "$SBOM_URL" = "$RELEASE_BASE/$SBOM_NAME" ] || rk_die "Bound evidence URL mismatch"
case "$TARGET" in
  macos-*) [ "$ASSET_SIG_POLICY" = "developer-id-notarized" ] || rk_die "macOS asset must require developer-id-notarized" ;;
  linux-*) [ "$ASSET_SIG_POLICY" = "manifest-sha256-only" ] || rk_die "Linux asset must require manifest-sha256-only" ;;
esac
rk_receive "checksums.json" "$CHECKSUMS_PATH"
[ "$(rk_sha256 "$CHECKSUMS_PATH")" = "$M_CS_SHA" ] || rk_die "checksums.json is not manifest-bound"
[ "$(rk_json map "$CHECKSUMS_PATH" assets "$ASSET_NAME")" = "$ASSET_SHA" ] || rk_die "Asset checksum differs from bound checksums"
[ "$(rk_json map "$CHECKSUMS_PATH" assets "$PROV_NAME")" = "$PROV_SHA" ] && [ "$(rk_json map "$CHECKSUMS_PATH" assets "$SBOM_NAME")" = "$SBOM_SHA" ] || rk_die "Bound provenance/SBOM checksums are missing"
ARCHIVE_PATH="$WORK/$ASSET_NAME"
PROV_PATH="$WORK/$PROV_NAME"
SBOM_PATH="$WORK/$SBOM_NAME"
rk_receive "$ASSET_NAME" "$ARCHIVE_PATH"
[ "$(rk_sha256 "$ARCHIVE_PATH")" = "$ASSET_SHA" ] || rk_die "Archive checksum mismatch"
rk_receive "$PROV_NAME" "$PROV_PATH"
[ "$(rk_sha256 "$PROV_PATH")" = "$PROV_SHA" ] || rk_die "Provenance checksum mismatch"
rk_receive "$SBOM_NAME" "$SBOM_PATH"
[ "$(rk_sha256 "$SBOM_PATH")" = "$SBOM_SHA" ] || rk_die "SBOM checksum mismatch"
tar -tzf "$ARCHIVE_PATH" | awk '{ if ($0 == "" || substr($0, 1, 1) == "/") exit 1; n = split($0, p, "/"); for (i = 1; i <= n; i++) if (p[i] == "..") exit 1 }' || rk_die "Archive path escapes staging root"
tar -tvzf "$ARCHIVE_PATH" | awk '{ t = substr($1, 1, 1); if (t != "-" && t != "d") exit 1; if (index($0, " link to ") > 0 || index($0, " -> ") > 0) exit 1 }' || rk_die "Archive link or special entry is refused"
STAGE="$WORK/stage"; mkdir -p "$STAGE"
tar -xzf "$ARCHIVE_PATH" -C "$STAGE"
STAGE_REAL="$(cd "$STAGE" && pwd -P)"
if [ -n "$(find "$STAGE_REAL" -type l)" ]; then rk_die "Archive link or special entry is refused"; fi
STAGE_EXE="$STAGE_REAL/$ASSET_EXE"
[ -f "$STAGE_EXE" ] || rk_die "Release executable missing"
[ -x "$STAGE_EXE" ] || rk_die "Release executable is not executable"
case "$TARGET" in
  macos-*)
    codesign --verify --strict "$STAGE_EXE" >/dev/null 2>&1 || rk_die "Native macOS signature is invalid"
    CS_INFO="$(codesign --display --verbose=2 "$STAGE_EXE" 2>&1)" || rk_die "Native macOS signature inspection failed"
    printf "%s\n" "$CS_INFO" | grep -q 'Signature=adhoc' && rk_die "Ad-hoc macOS signature is refused"
    printf "%s\n" "$CS_INFO" | grep -q 'Authority=Developer ID Application:' || rk_die "macOS binary lacks Developer ID Application authority"
    printf "%s\n" "$CS_INFO" | grep -q '(runtime)' || rk_die "macOS binary lacks hardened runtime flag"
    printf "%s\n" "$CS_INFO" | grep -q '^Timestamp=' || rk_die "macOS binary lacks secure Apple timestamp"
    if [ -n "$MACOS_TEAM_ID" ]; then printf "%s\n" "$CS_INFO" | grep -q "^TeamIdentifier=$MACOS_TEAM_ID$" || rk_die "macOS binary TeamIdentifier mismatch"; fi
    SPCTL_INFO="$(spctl -a -vv --type execute "$STAGE_EXE" 2>&1 || true)"
    printf "%s\n" "$SPCTL_INFO" | grep -q 'source=Unnotarized Developer ID' && rk_die "macOS binary is not notarized by Apple"
    printf "%s\n" "$SPCTL_INFO" | grep -qE 'source=Notarized Developer ID|the code is valid but does not seem to be an app' || rk_die "Native macOS notarization check failed"
    ;;
esac
printf "%s\n" "$VERSION" > "$STAGE_REAL/.rightkit-release-version"
STAGING_DIR="$VERSIONS_DIR/.$VERSION.staging.$$"
TARGET_DIR="$VERSIONS_DIR/$VERSION"
REPLACED_DIR="$VERSIONS_DIR/.$VERSION.replaced.$$"
PRIOR_LINK=""
PRIOR_DIR=""
if [ -L "$CURRENT" ]; then PRIOR_LINK="$(readlink "$CURRENT")"; fi
rm -rf "$STAGING_DIR" "$REPLACED_DIR"
mv "$STAGE_REAL" "$STAGING_DIR"
if [ -e "$TARGET_DIR" ]; then mv "$TARGET_DIR" "$REPLACED_DIR"; fi
mv "$STAGING_DIR" "$TARGET_DIR"
if [ -d "$CURRENT" ] && [ ! -L "$CURRENT" ]; then
  PRIOR_DIR="$INSTALL_ROOT/current.previous.$$"
  mv "$CURRENT" "$PRIOR_DIR"
fi
ln -sfn "versions/$VERSION" "$CURRENT"
ACTIVE_VERSION="$VERSION"
ACTIVE_VERSION_ROOT="$TARGET_DIR"
STABLE_EXE="$CURRENT/$ASSET_EXE"
rk_rollback() {
  _reason="$1"
  if [ -n "$PRIOR_LINK" ]; then ln -sfn "$PRIOR_LINK" "$CURRENT"
  elif [ -n "$PRIOR_DIR" ] && [ -e "$PRIOR_DIR" ]; then rm -f "$CURRENT"; mv "$PRIOR_DIR" "$CURRENT"
  else rm -f "$CURRENT"; fi
  rm -rf "$TARGET_DIR"
  if [ -e "$REPLACED_DIR" ]; then mv "$REPLACED_DIR" "$TARGET_DIR"; fi
  if [ -n "$PRIOR_VERSION" ] && [ "$NO_POST_SWAP" -eq 0 ] && [ -x "$CURRENT/$DEFAULT_EXEC_PATH" ]; then
    ACTIVE_VERSION="$PRIOR_VERSION"
    ACTIVE_VERSION_ROOT="$(cd "$CURRENT" && pwd -P)"
    rk_run_post_swap "$CURRENT/$DEFAULT_EXEC_PATH" || printf "%s: warning: rollback post-swap failed\n" "$PRODUCT" >&2
  fi
  rk_die "$_reason"
}
rk_run_preflight "$STABLE_EXE" || rk_rollback "Activation preflight failed"
if [ "$NO_POST_SWAP" -eq 0 ]; then rk_run_post_swap "$STABLE_EXE" || rk_rollback "Post-swap hook failed"; fi
HEALTH_OUT="$WORK/health.json"
rk_run_status "$STABLE_EXE" > "$HEALTH_OUT" || rk_rollback "Health status command failed"
rk_assert_health "$HEALTH_OUT" || rk_rollback "Health assertion failed"
if [ -e "$REPLACED_DIR" ]; then rm -rf "$REPLACED_DIR"; fi
if [ -n "$PRIOR_DIR" ] && [ -e "$PRIOR_DIR" ]; then rm -rf "$PRIOR_DIR"; fi
printf "%s %s installed at %s\n" "$PRODUCT" "$VERSION" "$CURRENT"
