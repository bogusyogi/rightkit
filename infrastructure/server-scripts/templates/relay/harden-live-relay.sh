#!/usr/bin/env bash
set -euo pipefail

KIT=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
HOST=@HOST@
RELAY=@UNIT@
CONF_DIR=@CONFIG_DIR@
CALLBACK=http://127.0.0.1:@CALLBACK_PORT@/admit
BIN=@BIN_DIR@
UNITS=/etc/systemd/system
DROPIN=$UNITS/$RELAY.d/10-@NAME@-hardening.conf
NFT=/etc/nftables.d/@NAME@-relay.nft
NFT_UNIT=@NAME@-relay-nft.service
SITE_USER=@SITE_USER@
NGINX=@NGINX_DIR@
NGINX_CONF=$NGINX/@NGINX_CONF@
NGINX_CERTS=$NGINX/@NGINX_CERTS@
NGINX_RELOAD=@NGINX_RELOAD@
LINEAGE=/etc/letsencrypt/live/$HOST
BACKUPS=/var/backups/@NAME@-relay-harden
STAMP=$(date -u +%Y%m%dT%H%M%SZ)
BACKUP=$BACKUPS/$STAMP

SCRIPTS=(relay-cutoff.sh relay-revoke.sh relay-cert-deploy.sh)
KIT_UNITS=(relay-cutoff.service relay-cutoff.timer relay-revoke.service relay-revoke.path relay-revoke.timer relay-cert-renew.service relay-cert-renew.timer)
WATCHERS=(relay-cutoff.timer relay-revoke.path relay-revoke.timer)
RENEWAL=relay-cert-renew.timer
CERTS=("$CONF_DIR/fullchain.pem" "$CONF_DIR/privkey.pem" "$NGINX_CERTS/fullchain.pem" "$NGINX_CERTS/privkey.pem")
FILES=("$DROPIN" "$NFT" "$UNITS/$NFT_UNIT" "$NGINX_CONF" "${SCRIPTS[@]/#/$BIN/}" "${KIT_UNITS[@]/#/$UNITS/}")

say() { echo "== $*"; }
die() { echo "STOPPED: $*"; exit 1; }

load_firewall() {
  nft delete table inet @NAME@_relay 2>/dev/null || true
  nft -f "$NFT"
}

write_nginx_conf() { runuser -u "$SITE_USER" -- tee "$NGINX_CONF" <"$1" >/dev/null; }

put_back() {
  local saved=$BACKUP/files$1
  if [[ -e $saved && $1 == "$NGINX_CONF" ]]; then write_nginx_conf "$saved"
  elif [[ -e $saved ]]; then cp -a --remove-destination "$saved" "$1"
  elif grep -qxF "$1" "$BACKUP/absent"; then rm -f "$1"
  fi
}

restore() {
  set +e
  say "restoring from $BACKUP"
  local item
  for item in "${WATCHERS[@]}" "$RENEWAL"; do systemctl disable --now "$item" 2>/dev/null; done
  for item in "${FILES[@]}"; do put_back "$item"; done
  systemctl daemon-reload
  load_firewall
  "$NGINX_RELOAD"
  while read -r item; do systemctl enable --now "$item"; done <"$BACKUP/enabled"
  systemctl restart "$RELAY"
  sleep 3
  echo "the current certificate files were kept, not restored"
  systemctl is-enabled --quiet "$RENEWAL" 2>/dev/null || echo "automatic certificate renewal is off"
  if systemctl is-active --quiet "$RELAY"; then echo "restored; the relay is running"
  else echo "RESTORE INCOMPLETE: $RELAY is not running (journalctl -u $RELAY -n 30)"; fi
}

restore_certificates() {
  set +e
  say "restoring the certificate files from $BACKUP"
  local item
  for item in "${CERTS[@]}"; do put_back "$item"; done
  "$NGINX_RELOAD"
  echo "the certificate step failed; the limits, the revoke watcher and the byte cutoff stay in place"
  echo "the relay serves the certificate it had: $(openssl x509 -in "$CONF_DIR/fullchain.pem" -noout -enddate)"
}

[[ $EUID -eq 0 ]] || die "run with sudo"

if [[ ${1:-} == rollback ]]; then
  saved=("$BACKUPS"/*/)
  BACKUP=${2:-${saved[-1]%/}}
  [[ -d $BACKUP/files && -f $BACKUP/absent && -f $BACKUP/enabled ]] || die "no backup at $BACKUP"
  restore
  systemctl is-active --quiet "$RELAY"
  exit
fi
[[ $# -eq 0 ]] || die "usage: harden-live-relay.sh [rollback [backup folder]]"

LOG=/var/log/@NAME@-relay-harden-$STAMP.log
install -m 0640 -o root -g "$SITE_USER" /dev/null "$LOG"
exec > >(tee -a "$LOG") 2>&1

PHASE=preflight
finish() {
  local code=$?
  trap - EXIT
  case $PHASE in
    preflight) [[ $code == 0 ]] || echo "nothing was changed" ;;
    apply) restore ;;
    certificate) restore_certificates ;;
  esac
  echo "log: $LOG"
  exit "$code"
}
trap finish EXIT

say "preflight"
for tool in nft curl openssl certbot runuser docker "$NGINX_RELOAD"; do command -v "$tool" >/dev/null || die "missing $tool"; done
for f in relay.nginx.conf "${SCRIPTS[@]}" "${KIT_UNITS[@]}"; do [[ -f $KIT/$f ]] || die "missing $KIT/$f"; done
for f in "${CERTS[@]}"; do [[ -f $f ]] || die "missing $f"; done
for f in "$BIN" "$NGINX/@NGINX_CONF_FOLDER@" "$NGINX/@WEBROOT@"; do [[ -d $f ]] || die "missing folder $f"; done
grep -Fq "access = { http = { url = \"$CALLBACK\" } }" "$CONF_DIR/relay.toml" || die "relay.toml does not admit by the callback; @ADMISSION_HINT@"
[[ ! -e $CONF_DIR/relay-disabled ]] || die "the relay is switched off by $CONF_DIR/relay-disabled"
systemctl is-active --quiet "$RELAY" || die "$RELAY is not running"
systemctl is-active --quiet rightkit-mesh-admission.service || die "rightkit-mesh-admission.service is not running"
[[ $(stat -c %U "$NGINX_CERTS") == root ]] || die "$NGINX_CERTS is not owned by root"
RELAY_UID=$(id -u @RELAY_USER@)
ACCOUNT=$(sed -n 's/^account = //p' /etc/letsencrypt/renewal/*.conf | sort | uniq -c | sort -rn | awk 'NR == 1 { print $2 }')
[[ $ACCOUNT =~ ^[0-9a-f]{32}$ ]] || die "no certbot account found in /etc/letsencrypt/renewal"

say "backup: $BACKUP"
install -d -m 0700 "$BACKUPS"
mkdir -m 0700 "$BACKUP" "$BACKUP/files"
: >"$BACKUP/absent"
: >"$BACKUP/enabled"
for f in "${FILES[@]}" "${CERTS[@]}"; do
  if [[ -e $f ]]; then cp -a --parents "$f" "$BACKUP/files/"; else echo "$f" >>"$BACKUP/absent"; fi
done
for u in "${WATCHERS[@]}" "$RENEWAL"; do
  if systemctl is-enabled --quiet "$u" 2>/dev/null; then echo "$u" >>"$BACKUP/enabled"; fi
done

PHASE=apply
say "relay unit, firewall and nginx limits"
install -d -m 0755 "$(dirname "$DROPIN")" "$(dirname "$NFT")"
for f in "${SCRIPTS[@]}"; do install -o root -g root -m 0755 "$KIT/$f" "$BIN/$f"; done
for f in "${KIT_UNITS[@]}"; do install -o root -g root -m 0644 "$KIT/$f" "$UNITS/$f"; done
cat >"$DROPIN" <<EOF2
[Unit]
Wants=rightkit-mesh-admission.service
After=rightkit-mesh-admission.service
ConditionPathExists=!$CONF_DIR/relay-disabled

[Service]
ExecStartPre=/usr/bin/test -s $CONF_DIR/relay.toml
ExecStartPre=/usr/bin/grep -Fq 'access = { http = { url = "$CALLBACK" } }' $CONF_DIR/relay.toml
ExecStartPre=/usr/bin/test -s $CONF_DIR/relay-admission.env
EnvironmentFile=$CONF_DIR/relay-admission.env
IPAccounting=yes
InaccessiblePaths=@HIDDEN_PATHS@
ProtectProc=invisible
ProcSubset=pid
PrivateDevices=yes
ProtectKernelTunables=yes
ProtectKernelModules=yes
ProtectKernelLogs=yes
ProtectControlGroups=yes
ProtectClock=yes
ProtectHostname=yes
RestrictSUIDSGID=yes
RestrictNamespaces=yes
RestrictRealtime=yes
LockPersonality=yes
MemoryDenyWriteExecute=yes
CapabilityBoundingSet=
AmbientCapabilities=
SystemCallArchitectures=native
SystemCallFilter=@system-service
SystemCallFilter=~@privileged @resources
RestrictAddressFamilies=AF_INET AF_INET6 AF_UNIX AF_NETLINK
UMask=0077
EOF2
cat >"$NFT" <<EOF2
table inet @NAME@_relay {
  set relay_tcp_rate { type ipv4_addr; flags dynamic, timeout; timeout 1m; }
  set relay_udp_rate { type ipv4_addr; flags dynamic, timeout; timeout 1m; }
  chain input {
    type filter hook input priority -5; policy accept;
    tcp dport @HTTPS_PORT@ ip saddr { 127.0.0.0/8, 172.16.0.0/12 } accept
    tcp dport @HTTPS_PORT@ ct state new add @relay_tcp_rate { ip saddr limit rate over 30/minute burst 60 packets } drop
    udp dport @QUIC_PORT@ add @relay_udp_rate { ip saddr limit rate over 600/minute burst 300 packets } drop
  }
  chain output {
    type filter hook output priority -5; policy accept;
    oifname "lo" meta skuid $RELAY_UID ip daddr 127.0.0.1 tcp dport @CALLBACK_PORT@ ct state new accept
    oifname "lo" meta skuid $RELAY_UID ct state new drop
  }
}
EOF2
nft -c -f "$NFT"
load_firewall
cat >"$UNITS/$NFT_UNIT" <<EOF2
[Unit]
Description=nftables limits for the @PRODUCT@ relay (@ISSUE@)
After=nftables.service ufw.service
Before=$RELAY
[Service]
Type=oneshot
RemainAfterExit=yes
ExecStartPre=-/usr/sbin/nft delete table inet @NAME@_relay
ExecStart=/usr/sbin/nft -f $NFT
[Install]
WantedBy=multi-user.target
EOF2
diff -u "$NGINX_CONF" "$KIT/relay.nginx.conf" || true
write_nginx_conf "$KIT/relay.nginx.conf"
"$NGINX_RELOAD"

systemctl daemon-reload
systemctl enable --now "$NFT_UNIT"
T0=$(date '+%Y-%m-%d %H:%M:%S')
systemctl restart "$RELAY"
sleep 3
systemctl is-active --quiet "$RELAY" || die "the relay did not start (journalctl -u $RELAY -n 30)"
for url in "https://$HOST:@HTTPS_PORT@/ping" "https://$HOST/ping"; do
  code=$(curl -s -o /dev/null -m 10 -w '%{http_code}' "$url") || code=000
  [[ $code == 200 ]] || die "$url answers $code"
done
echo "waiting up to 60 s for a device to be admitted again"
admitted=0
for _ in $(seq 1 30); do
  seen=$(journalctl -u rightkit-mesh-admission --since "$T0" --no-pager || true)
  if grep -q '"admission.allow"' <<<"$seen"; then admitted=1; break; fi
  sleep 2
done
[[ $admitted == 1 ]] || die "no device was admitted in 60 s"
[[ $(systemctl show "$RELAY" -p IPEgressBytes --value) =~ ^[0-9]+$ ]] || die "the byte counter does not count"

say "revoke watcher and byte cutoff"
systemctl start relay-revoke.service relay-cutoff.service
systemctl enable --now "${WATCHERS[@]}"
systemctl is-active "${WATCHERS[@]}"

say "one noisy client on 443 does not slow another"
CONTAINER=$(docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}} {{end}}' @CONTAINER@ | awk '{ print $1 }' || true)
PUBLIC=$(getent ahostsv4 "$HOST" | awk 'NR == 1 { print $1 }' || true)
noisy=$(curl -s -o /dev/null -m 30 -w '%{http_code}\n' --interface "$PUBLIC" --resolve "$HOST:443:$CONTAINER" "https://$HOST/ping?n=[1-100]" || true)
quiet=$(curl -s -o /dev/null -m 10 -w '%{http_code}' --resolve "$HOST:443:$CONTAINER" "https://$HOST/ping" || true)
echo "100 quick requests from $PUBLIC: $(grep -c '^200$' <<<"$noisy" || true) answered, $(grep -c '^429$' <<<"$noisy" || true) refused; another address right after: $quiet"

say "checks"
curl -fsS -o /dev/null -w "@SITE@ %{http_code}\n" https://@SITE@/ || echo "@SITE@ FAILED"
if runuser -u @RELAY_USER@ -- timeout 3 bash -c 'exec 3<>/dev/tcp/127.0.0.1/@BLOCKED_PORT@' 2>/dev/null; then echo "WARNING: the relay user reached @BLOCKED_SERVICE@"
else echo "ok: the relay user cannot reach @BLOCKED_SERVICE@"; fi
systemd-analyze security "$RELAY" --no-pager | tail -1 || true

PHASE=certificate
say "certificate renewal"
if [[ ! -f /etc/letsencrypt/renewal/$HOST.conf ]]; then
  certbot certonly --non-interactive --account "$ACCOUNT" --webroot -w "$NGINX/@WEBROOT@" -d "$HOST" --cert-name "$HOST" \
    --key-type ecdsa --deploy-hook "$BIN/relay-cert-deploy.sh"
fi
certbot renew --cert-name "$HOST" --dry-run --run-deploy-hooks --no-directory-hooks --no-random-sleep-on-renew \
  --deploy-hook "$BIN/relay-cert-deploy.sh"
sleep 2
fingerprint() { openssl x509 -noout -fingerprint -sha256; }
want=$(fingerprint <"$LINEAGE/cert.pem")
[[ $(fingerprint <"$CONF_DIR/fullchain.pem") == "$want" ]] || die "the renewal hook did not install the certificate in $CONF_DIR"
served=$(openssl s_client -connect "$HOST:443" -servername "$HOST" </dev/null 2>/dev/null | fingerprint)
[[ $served == "$want" ]] || die "nginx does not serve the renewed certificate"
systemctl enable --now "$RENEWAL"
echo "443 serves the renewed certificate, $(openssl x509 -in "$LINEAGE/cert.pem" -noout -enddate); @HTTPS_PORT@ takes it within a day"

PHASE="done"
say "done"
echo "undo: sudo bash $KIT/harden-live-relay.sh rollback $BACKUP"
