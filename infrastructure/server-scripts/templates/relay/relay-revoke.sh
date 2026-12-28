#!/bin/sh
set -eu
UNIT=@UNIT@
LIST=@ALLOW_LIST@
GRANTS=@GRANTS@
STATE=@REVOKE_STATE_DIR@
GAP_SECONDS=300
LINK_MS=660000

for file in "$LIST" "$GRANTS"; do
  [ -r "$file" ] || { echo "relay-revoke: cannot read $file; nothing decided" >&2; exit 1; }
done
now=$(date +%s%3N)
awk -v now="$now" -v list="$LIST" '
  { sub(/#.*/, "") }
  NF == 0 { next }
  length($1) != 64 || $1 !~ /^[0-9a-fA-F]+$/ || NF > 2 { bad = 1; exit }
  NF == 2 && (FILENAME == list || $2 !~ /^[0-9]+$/) { bad = 1; exit }
  { id = tolower($1) }
  NF == 1 { ends[id] = "0"; next }
  $2 + 0 <= now + 0 { next }
  !(id in ends) || (ends[id] != "0" && ends[id] + 0 < $2 + 0) { ends[id] = $2 }
  END { if (bad) exit 1; for (id in ends) print id, ends[id] }
' "$LIST" "$GRANTS" >"$STATE/now" || { echo "relay-revoke: a line is not an endpoint id with an optional end time; nothing decided" >&2; exit 1; }

[ -e "$STATE/seen" ] || : >"$STATE/seen"
removed=$(awk -v now="$now" -v link="$LINK_MS" -v current="$STATE/now" -v out="$STATE/seen.new" '
  FILENAME == current { ends[$1] = $2; next }
  { first[$1] = $3 }
  !($1 in ends) && ($2 == "0" || $2 - $3 > link + 0) { removed++ }
  END {
    printf "" >out
    for (id in ends) print id, ends[id], ((id in first) ? first[id] : now) >out
    print removed + 0
  }
' "$STATE/now" "$STATE/seen")

if [ "$removed" -gt 0 ]; then
  last=$(cat "$STATE/restarted" 2>/dev/null || echo 0)
  since=$((now / 1000 - last))
  if [ "$since" -lt "$GAP_SECONDS" ]; then
    echo "relay-revoke: $removed removed, waiting: the last restart was $since s ago"
    exit 0
  fi
  systemctl try-restart "$UNIT"
  echo "$((now / 1000))" >"$STATE/restarted"
  echo "relay-revoke: $removed removed, restarted $UNIT"
fi
mv -f "$STATE/seen.new" "$STATE/seen"
