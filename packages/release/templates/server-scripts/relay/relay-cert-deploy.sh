#!/bin/sh
set -eu
NAME=@HOST@
RELAY_DIR=@CONFIG_DIR@
NGINX_DIR=@NGINX_DIR@/@NGINX_CERTS@
SRC=${RENEWED_LINEAGE:?set by certbot}

die() { echo "relay-cert-deploy: $*" >&2; exit 1; }

[ "$SRC" = "/etc/letsencrypt/live/$NAME" ] || die "$SRC is not the relay's certificate"
openssl x509 -in "$SRC/fullchain.pem" -noout -checkhost "$NAME" | grep -q 'does match' || die "the new certificate does not name $NAME"
# 86401: OpenSSL 4 passes -checkend N when exactly N seconds are left; a full day left or less is refused everywhere.
openssl x509 -in "$SRC/fullchain.pem" -noout -checkend 86401 >/dev/null || die "the new certificate ends within a day"
[ "$(openssl x509 -in "$SRC/fullchain.pem" -noout -pubkey)" = "$(openssl pkey -in "$SRC/privkey.pem" -pubout)" ] || die "the new key and certificate do not match"

ending=0
openssl x509 -in "$RELAY_DIR/fullchain.pem" -noout -checkend 172800 >/dev/null || ending=1

install -o root -g @RELAY_USER@ -m 0640 "$SRC/privkey.pem" "$SRC/fullchain.pem" "$RELAY_DIR/"

cd "$NGINX_DIR"
[ "$(stat -c %U .)" = root ] || die "$NGINX_DIR is not owned by root"
install -o root -g root -m 0600 "$SRC/privkey.pem" ./privkey.pem
install -o root -g root -m 0644 "$SRC/fullchain.pem" ./fullchain.pem
@NGINX_RELOAD@

[ "$ending" = 0 ] || systemctl try-restart @UNIT@
echo "relay-cert-deploy: installed, $(openssl x509 -in "$SRC/fullchain.pem" -noout -enddate)"
