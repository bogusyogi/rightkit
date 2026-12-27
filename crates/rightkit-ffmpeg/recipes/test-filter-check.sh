#!/bin/bash
# build-ffmpeg-windows.sh reads `ffmpeg -filters` to require its filters and to reject GPL's `eq`. The flag column is
# three characters in 7.1.5 and two in 9.1: a pattern written for one silently let `eq` through on the other.
# fixtures/ are lines from real builds of both; the `eq` line is added here in the same layout (no LGPL build has it).
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
recipe="$here/build-ffmpeg-windows.sh"
require="$(grep -F '$ev/filters.txt' "$recipe" | grep -F '$f' | sed -E 's/.*grep -qE "([^"]*)".*/\1/')"
reject="$(grep -F '$ev/filters.txt' "$recipe" | grep -F ' eq ' | sed -E 's/.*grep -qE "([^"]*)".*/\1/')"
test -n "$require" && test -n "$reject" || { echo "the recipe's filter patterns were not found" >&2; exit 1; }
for list in "$here"/fixtures/filters-*.txt; do
  for f in zscale tonemap overlay loudnorm drawtext scale; do
    grep -qE "${require//\$f/$f}" "$list" || { echo "$(basename "$list"): required filter $f not matched" >&2; exit 1; }
  done
  if grep -qE "$reject" "$list"; then echo "$(basename "$list"): eq matched in a list without it" >&2; exit 1; fi
  { cat "$list"; sed -n 's/ scale  *V->V/ eq                V->V/p' "$list" | head -1; } | grep -qE "$reject" \
    || { echo "$(basename "$list"): the GPL filter eq would slip past" >&2; exit 1; }
  echo "$(basename "$list"): ok"
done
