#!/bin/bash
# LGPL libmpv with shared FFmpeg libraries (Secure Transport) for macOS arm64.
#
#   build-libmpv-macos.sh --deps <prefix> --ffmpeg <ffmpeg tarball> --work <dir> --git <dir>
#
# <prefix> is the static freetype, fribidi, harfbuzz and libass prefix that
# `build-ffmpeg-macos.sh build --variant export-ass-zimg` leaves in <work>/<tag>/prefix.
# <git> holds checkouts of libplacebo (with submodules) and mpv at the commits in libmpv-sources.json; any other
# commit is refused.
# Needs meson, ninja, pkg-config and Xcode's swiftc on PATH.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
deps="" tarball="" work="" git=""
while [ $# -gt 0 ]; do
  case "$1" in
    --deps) deps="$2"; shift 2 ;;
    --ffmpeg) tarball="$2"; shift 2 ;;
    --work) work="$2"; shift 2 ;;
    --git) git="$2"; shift 2 ;;
    *) echo "unknown argument $1" >&2; exit 2 ;;
  esac
done
test -n "$deps" && test -n "$tarball" && test -n "$work" && test -n "$git" || { echo "--deps, --ffmpeg, --work and --git are required" >&2; exit 2; }

command -v git >/dev/null || { echo "git is required on PATH (it applies the mpv patch)" >&2; exit 1; }

# The checkouts must be the pinned commits: a tag can be moved. libplacebo's submodules follow its commit.
for name in libplacebo mpv; do
  want="$("${PYTHON:-python3}" -c 'import json,sys; print(json.load(open(sys.argv[1]))["sources"][sys.argv[2]]["commit"])' "$here/libmpv-sources.json" "$name" | tr -d '\r')"
  have="$(git -C "$git/$name" rev-parse HEAD)"
  test "$have" = "$want" || { echo "$name checkout is at $have; libmpv-sources.json pins $want" >&2; exit 1; }
done
if git -C "$git/libplacebo" submodule status --recursive | grep -q '^[-+U]'; then
  echo "libplacebo submodules are not at its pinned commits" >&2; exit 1
fi

prefix="$work/prefix" build="$work/build"
rm -rf "$prefix" "$build"; mkdir -p "$build"; cp -R "$deps" "$prefix"
sed -i '' "s|$deps|$prefix|g" "$prefix"/lib/pkgconfig/*.pc
export PKG_CONFIG_LIBDIR="$prefix/lib/pkgconfig" MACOSX_DEPLOYMENT_TARGET=15.0
NINJA="$(command -v ninja)"; export NINJA
unset PKG_CONFIG_PATH
jobs="$(sysctl -n hw.ncpu)"

meson setup "$build/placebo" "$git/libplacebo" --prefix "$prefix" --libdir lib --default-library static --buildtype release \
  -Dvulkan=disabled -Dshaderc=disabled -Dglslang=disabled -Dopengl=enabled -Dd3d11=disabled -Dlcms=disabled \
  -Dlibdovi=disabled -Ddemos=false -Dtests=false -Dunwind=disabled -Dxxhash=disabled
ninja -C "$build/placebo" -j"$jobs" install

tar -xf "$tarball" -C "$build"
(cd "$build"/ffmpeg-* && ./configure --prefix="$prefix" --disable-gpl --disable-nonfree --disable-autodetect \
  --enable-shared --disable-static --disable-programs --disable-doc --disable-debug \
  --enable-securetransport --enable-videotoolbox --enable-audiotoolbox --enable-zlib \
  --install-name-dir=@rpath --cc="clang -arch arm64" && make -j"$jobs" && make install)

# mpv 0.42.0 names a Vulkan-only class in its window code; without this it does not compile with Vulkan off.
p="$here/libmpv-patches/macos-view-without-vulkan.patch"
git -C "$git/mpv" apply --ignore-whitespace --reverse --check "$p" 2>/dev/null || git -C "$git/mpv" apply --ignore-whitespace "$p"
meson setup "$build/mpv" "$git/mpv" --prefix "$prefix" --libdir lib --default-library shared --prefer-static --buildtype release \
  -Dgpl=false -Dcplayer=false -Dlibmpv=true -Dbuild-date=false -Dlua=disabled -Djavascript=disabled \
  -Dlibarchive=disabled -Dlibbluray=disabled -Dvapoursynth=disabled -Drubberband=disabled -Duchardet=disabled \
  -Dzimg=disabled -Dlcms2=disabled -Dvulkan=disabled -Dswift-build=enabled -Dcocoa=enabled -Dgl-cocoa=enabled \
  -Dcoreaudio=enabled -Dmanpage-build=disabled -Dhtml-build=disabled
ninja -C "$build/mpv" -j"$jobs" install

grep -qE '^#define FFMPEG_LICENSE "LGPL version 2.1 or later"' "$build"/ffmpeg-*/config.h || { echo "FFmpeg is not LGPL" >&2; exit 1; }
# Only system libraries and our own FFmpeg may be imported.
if otool -L "$prefix"/lib/libmpv.2.dylib "$prefix"/lib/lib{av,sw}*.dylib | grep -E '^[[:space:]]' | grep -vE "@rpath/|/usr/lib/|/System/|$prefix/lib/libmpv"; then
  echo "unexpected library import" >&2; exit 1
fi
echo "libmpv built in $prefix/lib"
