#!/bin/sh
# Runs the ten proof cases and fails unless each one ends with the exit code the design expects.
# Usage: sh assert.sh <folder holding the Go gate's *.go files> [work folder]
# Added in R2.1. The cases and inputs are run.sh's, unchanged.
set -u
SRC=${1:?give the folder holding the gate source}
WORK=${2:-$(mktemp -d)}
HERE=$(cd "$(dirname "$0")" && pwd)
OUT="$WORK/assert-transcript.txt"
mkdir -p "$WORK"
sh "$HERE/run.sh" "$SRC" "$WORK/run" > "$OUT" 2>&1 || { echo "FAIL: run.sh could not build or start the gate"; exit 9; }
# case label : expected exit code
EXPECT="1:0 2:0 3:1 4:2 4b:2 5:1 6:2 7:1 8:0 9:3"
GOT=$(awk '/^=== /{label=$2; sub(/\.$/,"",label)} /^exit code: /{printf "%s:%s ", label, $3}' "$OUT" | sed 's/ $//')
fail=0
for want in $EXPECT; do
  case " $GOT " in *" $want "*) echo "ok   case ${want%%:*} exits ${want##*:}" ;; *) echo "FAIL case ${want%%:*}: expected exit ${want##*:}"; fail=1 ;; esac
done
# three things the design rests on, checked in the output and not only by exit code
grep -q 'only the release profile is built: add --release' "$OUT" || { echo "FAIL: the refusal of a step without --release is not in the --json output"; fail=1; }
grep -q 'git rev-parse HEAD equals GATE_COMMIT: yes' "$OUT" || { echo "FAIL: git inside a check does not see the gate's commit"; fail=1; }
grep -q 'git status is clean: yes' "$OUT" || { echo "FAIL: a check's copy of the commit is not clean"; fail=1; }
[ "$fail" = 0 ] && echo "PASS: 10 cases, 3 content checks. Transcript: $OUT" || echo "FAILED. Transcript: $OUT"
exit $fail
