#!/usr/bin/env bash
# orthic#33 linker measurement on macOS: picks the linker from K33_LD (not in cargo's fingerprint) and logs the wall
# time of the final link alone to K33_LOG. Measurement only.
s=$(python3 -c 'import time; print(time.time())')
case "${K33_LD:-default}" in
  lld) cc "$@" --ld-path="$K33_LLD"; rc=$? ;;
  *)   cc "$@"; rc=$? ;;
esac
e=$(python3 -c 'import time; print(time.time())')
echo "${K33_LD:-default} link rc=$rc $(python3 -c "print(f'{$e-$s:.3f}')") s" >> "$K33_LOG"
exit $rc
