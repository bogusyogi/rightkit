#!/usr/bin/env bash
set -euo pipefail

ADMIT_BIN_SRC=${1:-}
ADMIT_BIN_SHA=${2:-}
KIT=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
CONF=@CONFIG_DIR@/relay.toml
LIST=@ALLOW_LIST@
ENVF=@CONFIG_DIR@/relay-admission.env
ADMIT_UNIT=/etc/systemd/system/rightkit-mesh-admission.service
ENGINE_DROPIN=/etc/systemd/system/@NAME@-engine.service.d/20-relay-admit.conf
GRANTS=@GRANTS@
GRANTS_DIR=$(dirname "$GRANTS")
CALLBACK=http://127.0.0.1:@CALLBACK_PORT@/admit
STAMP=$(date -u +%Y%m%dT%H%M%SZ)
BACKUP=/var/backups/@NAME@-relay-admit/$STAMP

say() { echo "== $*"; }
die() { echo "STOPPED: $*"; exit 1; }
is_id() { [[ $1 =~ ^[0-9a-f]{64}$ ]]; }

[[ $EUID -eq 0 ]] || die "run with sudo"
[[ -f $ADMIT_BIN_SRC && $ADMIT_BIN_SHA =~ ^[0-9a-f]{64}$ ]] || die "usage: sudo bash admission-setup.sh <rightkit-mesh-admission binary> <its sha256>"

say "preflight"
[[ "$(sha256sum "$ADMIT_BIN_SRC" | cut -d' ' -f1)" == "$ADMIT_BIN_SHA" ]] || die "admission binary checksum differs"
[[ -f $CONF ]] || die "missing $CONF"
[[ -f $KIT/rightkit-mesh-admission.service ]] || die "missing $KIT/rightkit-mesh-admission.service"
grep -Eq '^access = \{ allowlist = \[' "$CONF" || grep -Fq "access = { http = { url = \"$CALLBACK\" } }" "$CONF" \
  || die "$CONF admits neither by allowlist nor by the callback: unexpected state"
as_engine() { runuser -u @NAME@ -- env HOME=/var/lib/@NAME@ "$@"; }
BOX_ID=""
for _ in $(seq 1 20); do BOX_ID=$(as_engine /usr/local/bin/@NAME@ device relay-id 2>/dev/null | tr -d '[:space:]') && is_id "$BOX_ID" && break; sleep 2; done
is_id "$BOX_ID" || die "the engine under user @NAME@ does not answer device relay-id"
echo "box id: $BOX_ID"

say "admission service"
install -d -m 0700 "$(dirname "$BACKUP")"; mkdir -m 0700 "$BACKUP"
cp -a "$CONF" "$BACKUP/"
[[ -e $LIST ]] && cp -a "$LIST" "$BACKUP/" || :
getent group @ADMIT_GROUP@ >/dev/null || groupadd --system @ADMIT_GROUP@
if id @ADMIT_USER@ >/dev/null 2>&1; then usermod -aG @ADMIT_GROUP@ @ADMIT_USER@
else useradd --system --user-group --no-create-home --shell /usr/sbin/nologin -G @ADMIT_GROUP@ @ADMIT_USER@; fi
install -d -o @NAME@ -g @ADMIT_GROUP@ -m 2750 "$GRANTS_DIR"
[[ -s $ENVF ]] || ( umask 077; printf 'IROH_RELAY_HTTP_BEARER_TOKEN=%s\n' "$(openssl rand -hex 32)" >"$ENVF.new" && mv -f "$ENVF.new" "$ENVF" )
chown root:root "$ENVF"; chmod 0600 "$ENVF"
install -d -m 0755 @BIN_DIR@
install -d -o root -g @ADMIT_GROUP@ -m 0750 "$(dirname "$LIST")"
install -m 0755 "$ADMIT_BIN_SRC" @BIN_DIR@/rightkit-mesh-admission
if grep -Eq '^access = \{ allowlist = \[' "$CONF"; then
  ids=$(awk '/^access = \{ allowlist = \[/{on=1} on{print; if ($0 ~ /\] *\}/) exit}' "$CONF" | sed 's/#.*//' | { grep -oE '"[0-9a-fA-F]{64}"' || true; } | tr -d '"' | tr 'A-F' 'a-f')
  [[ -n $ids ]] || die "no ids in the relay.toml allowlist"
  { echo "# Relay allowlist floor (operator), from relay.toml on $STAMP. One endpoint id per line."; echo "$ids"; } >"$LIST.new"
  chmod 0644 "$LIST.new"; mv -f "$LIST.new" "$LIST"
fi
grep -qx "$BOX_ID" <(sed 's/#.*//;s/ //g' "$LIST") || die "the box's own id is not in $LIST"
install -d -m 0755 "$(dirname "$ENGINE_DROPIN")"
cat >"$ENGINE_DROPIN" <<EOF
[Service]
Environment=@NAME_UPPER@_RELAY_ADMIT_FILE=$GRANTS
ReadWritePaths=$GRANTS_DIR
UMask=0027
EOF
install -m 0644 "$KIT/rightkit-mesh-admission.service" "$ADMIT_UNIT"
systemctl daemon-reload
systemctl restart @NAME@-engine.service
systemctl enable --now rightkit-mesh-admission.service
for _ in $(seq 1 15); do [[ -s $GRANTS ]] && break; sleep 2; done
[[ -s $GRANTS ]] || die "the engine wrote no grant file at $GRANTS (journalctl -u @NAME@-engine)"
stat -c '%U:%G %a' "$GRANTS" | grep -x '@NAME@:@ADMIT_GROUP@ 640' >/dev/null || die "grant file is $(stat -c '%U:%G %a' "$GRANTS"), not @NAME@:@ADMIT_GROUP@ 640"
grep -q "^$BOX_ID" "$GRANTS" || die "grant file does not list the box"
echo "grant file: $(grep -cvE '^\s*(#|$)' "$GRANTS") entries"
set -a
# shellcheck source=/dev/null
. "$ENVF"
set +a
ask() { curl -s -m 5 -o - -w ' %{http_code}' -X POST -H "Authorization: Bearer $2" -H "X-Iroh-NodeId: $1" "$CALLBACK"; }
sleep 1
while read -r id; do
  id=${id//[[:space:]]/}; [[ -n $id ]] || continue
  [[ "$(ask "$id" "$IROH_RELAY_HTTP_BEARER_TOKEN")" == "true 200" ]] || die "admission refuses allowlisted $id"
done < <(sed 's/#.*//' "$LIST")
[[ "$(ask "$(openssl rand -hex 32)" "$IROH_RELAY_HTTP_BEARER_TOKEN")" != "true 200" ]] || die "admission admits a random id"
[[ "$(ask "$BOX_ID" wrong-token-wrong-token-wrong-token-xx)" != "true 200" ]] || die "admission ignores the token"
echo "admission answers: allowlist yes, random no, wrong token no"
say "done"
echo "operator floor $LIST; grants $GRANTS (written by the @NAME@ engine); backup: $BACKUP"
