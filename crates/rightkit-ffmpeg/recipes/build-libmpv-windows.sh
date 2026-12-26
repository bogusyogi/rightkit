#!/bin/bash
# LGPL libmpv with shared FFmpeg libraries (SChannel) for Windows x64, from an MSYS2 MINGW64 shell.
#
#   build-libmpv-windows.sh --deps <prefix> --ffmpeg <ffmpeg tarball> --work <dir> --git <dir>
#
# <prefix> is the static freetype, fribidi, harfbuzz, libass and zlib prefix that
# `build-ffmpeg-windows.sh build --variant export-ass-zimg` leaves in <work>/<tag>/prefix.
# <git> holds checkouts of libplacebo (with submodules) and mpv at the commits in libmpv-sources.json; any other
# commit is refused.
# PKG_CONFIG names a native pkgconf; needs meson, ninja, nasm and make on PATH.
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
test -n "${PKG_CONFIG:-}" || { echo "PKG_CONFIG is required" >&2; exit 2; }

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
win="$(cygpath -m "$prefix")"
for f in "$prefix"/lib/pkgconfig/*.pc; do sed -i -E "s|^prefix=.*|prefix=$win|; s|$(cygpath -m "$deps")|$win|g; s|$deps|$win|g" "$f"; done
export PKG_CONFIG PKG_CONFIG_LIBDIR="$win/lib/pkgconfig"
unset PKG_CONFIG_PATH
jobs="$(nproc)"

meson setup "$build/placebo" "$git/libplacebo" --prefix "$win" --libdir lib --default-library static --buildtype release \
  -Dvulkan=disabled -Dshaderc=disabled -Dglslang=disabled -Dopengl=enabled -Dd3d11=disabled -Dlcms=disabled \
  -Dlibdovi=disabled -Ddemos=false -Dtests=false -Dunwind=disabled -Dxxhash=disabled
ninja -C "$build/placebo" -j"$jobs" install

tar -xf "$tarball" -C "$build"
(cd "$build"/ffmpeg-* && ./configure --prefix="$prefix" --disable-gpl --disable-nonfree --disable-autodetect \
  --enable-shared --disable-static --disable-programs --disable-doc --disable-debug \
  --enable-schannel --enable-d3d11va --enable-dxva2 --enable-zlib --enable-w32threads \
  --extra-cflags="-I$prefix/include" --extra-ldflags="-L$prefix/lib -static-libgcc" --pkg-config="$PKG_CONFIG" \
  && make -j"$jobs" && make install)

# mpv 0.42.0 with Direct3D output off: newer mingw-w64 already defines one GUID, and one filter needs a file only that
# output adds.
p="$here/libmpv-patches/windows-without-d3d11-output.patch"
git -C "$git/mpv" apply --ignore-whitespace --reverse --check "$p" 2>/dev/null || git -C "$git/mpv" apply --ignore-whitespace "$p"
meson setup "$build/mpv" "$git/mpv" --prefix "$win" --libdir lib --default-library shared --prefer-static --buildtype release \
  -Dc_link_args=-static-libgcc "-Dcpp_link_args=-static-libgcc -static-libstdc++" \
  -Dgpl=false -Dcplayer=false -Dlibmpv=true -Dbuild-date=false -Dlua=disabled -Djavascript=disabled \
  -Dlibarchive=disabled -Dlibbluray=disabled -Dvapoursynth=disabled -Drubberband=disabled -Duchardet=disabled \
  -Dzimg=disabled -Dlcms2=disabled -Dvulkan=disabled -Dd3d11=disabled -Dgl=enabled -Dgl-win32=enabled \
  -Dmanpage-build=disabled -Dhtml-build=disabled
ninja -C "$build/mpv" -j"$jobs" install

grep -qE '^#define FFMPEG_LICENSE "LGPL version 2.1 or later"' "$build"/ffmpeg-*/config.h || { echo "FFmpeg is not LGPL" >&2; exit 1; }
echo "libmpv built in $prefix/bin (still imports the toolchain's libwinpthread and libstdc++: not yet releasable)"
