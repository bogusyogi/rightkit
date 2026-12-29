#!/usr/bin/env bash
set -euo pipefail

BIN_SRC=${1:-}
BIN_SHA=${2:-}
KIT=$(cd "$(dirname "$0")" && pwd)
RELAY_URL=https://@HOST@:@HTTPS_PORT@
CONF=@CONFIG_DIR@/relay.toml
LIST=@ALLOW_LIST@
BIN=@BIN_DIR@/rightkit-mesh-mailbox
UNIT=rightkit-mesh-mailbox.service
UNIT_FILE=/etc/systemd/system/$UNIT
DROPIN=$UNIT_FILE.d/10-@NAME@.conf
HARDENING=/etc/systemd/system/@UNIT@.d/10-@NAME@-hardening.conf
STAMP=$(date -u +%Y%m%dT%H%M%SZ)
BACKUP=/var/backups/@NAME@-mailbox/$STAMP

say() { echo "== $*"; }
die() { echo "STOPPED: $*"; exit 1; }

[[ $EUID -eq 0 ]] || die "run with sudo"
[[ -f $BIN_SRC && $BIN_SHA =~ ^[0-9a-f]{64}$ ]] || die "usage: sudo bash mailbox-setup.sh <rightkit-mesh-mailbox binary> <its sha256>"

say "preflight"
[[ "$(sha256sum "$BIN_SRC" | cut -d' ' -f1)" == "$BIN_SHA" ]] || die "mailbox binary checksum differs"
[[ -f $CONF ]] || die "missing $CONF"
[[ -f $KIT/$UNIT ]] || die "missing $KIT/$UNIT"
grep -Eq '^access = \{ (allowlist = \[|http = )' "$CONF" || die "$CONF admits neither by allowlist nor by the callback"
systemctl is-active --quiet @UNIT_NAME@ || die "@UNIT_NAME@ is not running"
if [[ ! -f $HARDENING ]]; then
  say "relay hardening is missing: applying it"
  bash "$KIT/harden-live-relay.sh" || die "harden-live-relay.sh failed"
fi

install -d -m 0700 "$(dirname "$BACKUP")"
mkdir -m 0700 "$BACKUP"
for f in "$CONF" "$LIST" "$BIN" "$UNIT_FILE" "$DROPIN"; do
  [[ -e $f ]] && cp -a --parents "$f" "$BACKUP/"
done
was_enabled=0
systemctl is-enabled --quiet "$UNIT" 2>/dev/null && was_enabled=1

rollback() {
  trap - ERR
  set +e
  echo "rolling back from $BACKUP"
  systemctl disable --now "$UNIT"
  for f in "$CONF" "$LIST" "$BIN" "$UNIT_FILE" "$DROPIN"; do
    if [[ -e $BACKUP$f ]]; then cp -a "$BACKUP$f" "$f"; else rm -f "$f"; fi
  done
  systemctl daemon-reload
  systemctl restart @UNIT_NAME@
  [[ $was_enabled == 1 ]] && systemctl enable --now "$UNIT"
  systemctl is-active @UNIT_NAME@ && echo "relay restored"
  exit 1
}
trap rollback ERR
fail() { echo "STOPPED: $*"; rollback; }

say "user, binary and endpoint list"
id @MAILBOX_USER@ >/dev/null 2>&1 || useradd --system --user-group --home /var/lib/rightkit-mesh-mailbox --shell /usr/sbin/nologin @MAILBOX_USER@
getent group @ADMIT_GROUP@ >/dev/null || groupadd --system @ADMIT_GROUP@
usermod -aG @ADMIT_GROUP@ @MAILBOX_USER@
install -d -m 0755 @BIN_DIR@
install -m 0755 "$BIN_SRC" "$BIN"
[[ -d $(dirname "$LIST") ]] || install -d -m 0755 "$(dirname "$LIST")"
if [[ ! -e $LIST ]]; then
  ids=$(awk '/^access = \{ allowlist = \[/{on=1} on{print; if ($0 ~ /\] *\}/) exit}' "$CONF" | sed 's/#.*//' | { grep -oE '"[0-9a-fA-F]{64}"' || true; } | tr -d '"' | tr 'A-F' 'a-f')
  [[ -n $ids ]] || fail "no $LIST and no ids in the $CONF allowlist"
  { echo "# Endpoints allowed on the relay and the mailbox, from relay.toml on $STAMP. One id per line."; echo "$ids"; } >"$LIST.new"
  chmod 0644 "$LIST.new"
  mv -f "$LIST.new" "$LIST"
fi

say "service"
sed "s|https://<RELAY_HOST>:@HTTPS_PORT@|$RELAY_URL|" "$KIT/$UNIT" >"$UNIT_FILE"
install -d -m 0755 "$(dirname "$DROPIN")"
printf '[Service]\nSupplementaryGroups=@ADMIT_GROUP@\n' >"$DROPIN"
systemctl daemon-reload

start_mailbox() {
  local since line
  since=$(date '+%Y-%m-%d %H:%M:%S')
  systemctl restart "$UNIT"
  for _ in $(seq 1 45); do
    line=$(journalctl -u "$UNIT" --since "$since" -o cat --no-pager | grep -F 'mailbox.start' | tail -1 || true)
    if [[ -n $line ]]; then
      MAILBOX_ID=$(grep -oE '[0-9a-f]{64}' <<<"$line" | head -1)
      MAILBOX_SINCE=$since
      return 0
    fi
    sleep 2
  done
  journalctl -u "$UNIT" -n 20 --no-pager
  return 1
}
systemctl enable "$UNIT"
start_mailbox || fail "the mailbox did not start"
[[ $MAILBOX_ID =~ ^[0-9a-f]{64}$ ]] || fail "the mailbox printed no endpoint id"

say "admit the mailbox on the relay"
if grep -Eq '^access = \{ allowlist = \[' "$CONF" && ! grep -Fq "\"$MAILBOX_ID\"" "$CONF"; then
  sed -i "0,/^access = { allowlist = \[/s//access = { allowlist = [\"$MAILBOX_ID\", /" "$CONF"
  grep -Fq "\"$MAILBOX_ID\"" "$CONF" || fail "could not add the mailbox to $CONF"
fi
if ! grep -q "^$MAILBOX_ID" "$LIST"; then
  cp -p "$LIST" "$LIST.new"
  printf '\n%s  # mailbox\n' "$MAILBOX_ID" >>"$LIST.new"
  mv -f "$LIST.new" "$LIST"
fi
systemctl restart @UNIT_NAME@
sleep 3
systemctl is-active --quiet @UNIT_NAME@ || fail "the relay did not restart"
code=$(curl -s -o /dev/null -m 10 -w '%{http_code}' "$RELAY_URL/ping") || code=000
[[ $code == 200 ]] || fail "the relay answers $code"
start_mailbox || fail "the mailbox did not restart"
if journalctl -u "$UNIT" --since "$MAILBOX_SINCE" -o cat --no-pager | grep -F 'mailbox.relay.unreachable' >/dev/null; then
  fail "the mailbox cannot reach the relay"
fi

trap - ERR
say "done"
echo "mailbox id: $MAILBOX_ID"
echo "On each computer: @MAILBOX_COMMAND@ $MAILBOX_ID"
echo "Back up /var/lib/rightkit-mesh-mailbox/mailbox.key: it is the mailbox identity."
echo "Endpoint list: $LIST. A new device goes on it, and on the relay.toml allowlist while the relay admits by allowlist."
echo "Backup of the previous files: $BACKUP"
