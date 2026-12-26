#!/usr/bin/env bash
# One crate's check on a machine it shares with others (check-batch in publish-crate-owner.yml): the two scripts the check job runs, in
# its order. The archive follows the rows only when they ran to their end, red or not; either being red is this crate's red.
#   check-one.sh <crate> <linux|macos|windows>
set -uo pipefail
crate="$1"
system="$2"
ulimit -c 0
echo "### $crate, $system: machine ${RUNNER_NAME:-unnamed}" >> "${GITHUB_STEP_SUMMARY:-/dev/null}"
# What the crates before this one built is reused; it is dropped when the disk runs low, so that this crate has a result of its own.
free=$(df -Pk . | awk 'NR == 2 { print $4 }')
echo "$crate: $((free / 1048576)) GB free"
if [ "$free" -lt 6291456 ]; then echo "under 6 GB free: the shared build folder is emptied"; cargo clean || exit 1; fi
reached=$(mktemp)
status=0
GITHUB_OUTPUT="$reached" node scripts/ci/run-rows.mjs "$crate" "$system" || status=1
grep -qx "reached=true" "$reached" || { echo "::error::$crate: the rows did not run to their end"; exit 1; }
node scripts/ci/check-pack.mjs "$crate" "$system" || status=1
exit "$status"
