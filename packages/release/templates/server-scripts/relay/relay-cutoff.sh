#!/bin/sh
set -eu
UNIT=@UNIT@
FLAG=@CONFIG_DIR@/relay-disabled
STATE=@CUTOFF_STATE_DIR@/month
CARRY=@CUTOFF_STATE_DIR@/carry
BUDGET_BYTES=${BUDGET_BYTES:-322122547200}
# shellcheck source=/dev/null
[ -r @CONFIG_DIR@/cutoff.env ] && . @CONFIG_DIR@/cutoff.env

mkdir -p "$(dirname "$STATE")"
month=$(date -u +%Y-%m)
seen=$(cat "$STATE" 2>/dev/null || true)
if [ "$seen" != "$month" ]; then
  echo "$month" > "$STATE"
  echo "$month 0 0" > "$CARRY"
  if [ -n "$seen" ] && [ ! -e "$FLAG" ] && systemctl is-active --quiet "$UNIT"; then
    systemctl restart "$UNIT"
  fi
  exit 0
fi
[ -e "$FLAG" ] && exit 0
in=$(systemctl show "$UNIT" -p IPIngressBytes --value)
out=$(systemctl show "$UNIT" -p IPEgressBytes --value)
case "$in$out" in *[!0-9]*|'') echo "relay-cutoff: counter unreadable ('$in' '$out')" >&2; exit 0 ;; esac
live=$((in + out))
base=0; last=0
if read -r cm cb cl < "$CARRY" 2>/dev/null && [ "$cm" = "$month" ]; then
  case "$cb$cl" in *[!0-9]*|'') ;; *) base=$cb; last=$cl ;; esac
fi
[ "$live" -lt "$last" ] && base=$((base + last))
echo "$month $base $live" > "$CARRY"
total=$((base + live))
if [ "$total" -gt "$BUDGET_BYTES" ]; then
  touch "$FLAG"
  systemctl stop "$UNIT"
  echo "relay-cutoff: stopped $UNIT at $total bytes (budget $BUDGET_BYTES); remove $FLAG to allow it again" >&2
fi
