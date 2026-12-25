#!/bin/sh
set -eu

MARK='@MARK@'
UNIT_NAME=@UNIT@
purge=0
case "${1:-}" in
  "") ;;
  --purge-state) purge=1 ;;
  *) printf 'usage: uninstall.sh [--purge-state]\n' >&2; exit 64 ;;
esac
[ -n "${HOME:-}" ] || { printf 'HOME is not set\n' >&2; exit 1; }

base=${XDG_DATA_HOME:-$HOME/.local/share}
data=$base/@DATA_DIR@
bindir=$HOME/.local/bin
unit=${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user/$UNIT_NAME
pidfile=$data/engine.pid

have_systemd() {
  command -v systemctl >/dev/null 2>&1 && systemctl --user show-environment >/dev/null 2>&1
}

die() { printf 'uninstall: %s\n' "$*" >&2; exit 1; }

ours_unit=0
if [ -f "$unit" ]; then
  if grep -qxF "$MARK" "$unit"; then ours_unit=1
  else printf 'left %s alone: not written by install.sh\n' "$unit" >&2; fi
fi

unit_prop() { systemctl --user show -p "$1" --value "$UNIT_NAME" 2>/dev/null; }

ours_running() {
  me=$(id -u)
  for d in /proc/[0-9]*; do
    [ -e "$d" ] || continue
    e=$(readlink "$d/exe" 2>/dev/null) || e=""
    case "$e" in "$data"/versions/*/@ENGINE@*) return 0 ;; esac
    [ -z "$e" ] || continue
    cl=$(tr '\0' '\n' <"$d/cmdline" 2>/dev/null) || cl=""
    case "$cl" in
      *"$data"/versions/*/@ENGINE@*|*"$data"/current/@ENGINE@*) return 0 ;;
    esac
    n=$(awk '$1=="Name:"{print $2; exit}' "$d/status" 2>/dev/null) || n=""
    u=$(awk '$1=="Uid:"{print $2; exit}' "$d/status" 2>/dev/null) || u=""
    s=$(awk '$1=="State:"{print $2; exit}' "$d/status" 2>/dev/null) || s=""
    [ -e "$d" ] || continue
    case "$u" in ''|*[!0-9]*) return 0 ;; esac
    [ -n "$n" ] && [ -n "$s" ] || return 0
    [ "$s" != Z ] || continue
    case "$n" in @ENGINE@*) [ "$u" != "$me" ] || return 0 ;; esac
  done
  return 1
}

if [ "$ours_unit" -eq 1 ] && ! have_systemd; then
  die "$unit is ours but \`systemctl --user\` is unreachable here, so the engine cannot be proven stopped; nothing was removed. Run this in a session where \`systemctl --user\` works, or stop the service first"
fi
if [ "$ours_unit" -eq 1 ]; then
  systemctl --user stop "$UNIT_NAME" || die "systemctl --user stop $UNIT_NAME failed; nothing was removed, the engine may still run"
  i=0
  while :; do
    as=$(unit_prop ActiveState) || die "cannot read ActiveState of $UNIT_NAME; nothing was removed"
    case "$as" in
      inactive|failed)
        mp=$(unit_prop MainPID) || die "cannot read MainPID of $UNIT_NAME; nothing was removed"
        [ "$mp" = 0 ] && break
        ;;
      active|activating|deactivating|reloading) ;;
      *) die "unknown ActiveState \"$as\" for $UNIT_NAME; nothing was removed" ;;
    esac
    i=$((i + 1))
    [ $i -lt 30 ] || die "$UNIT_NAME still $as after 30 s; nothing was removed, the engine may still run"
    sleep 1
  done
fi

if [ -f "$pidfile" ]; then
  pid=$(cat "$pidfile" 2>/dev/null || true)
  case "$pid" in
    ''|*[!0-9]*) ;;
    *)
      exe=$(readlink "/proc/$pid/exe" 2>/dev/null || true)
      case "$exe" in
        "$data"/versions/*/@ENGINE@*)
          kill "$pid" 2>/dev/null || true
          i=0
          while [ $i -lt 20 ] && kill -0 "$pid" 2>/dev/null; do i=$((i + 1)); sleep 1; done
          if kill -0 "$pid" 2>/dev/null; then die "engine pid $pid did not stop; nothing was removed, the engine still runs"; fi
          ;;
        *) printf 'pidfile pid %s is not our engine; not touching it\n' "$pid" >&2 ;;
      esac
      ;;
  esac
fi

i=0
while ours_running && [ $i -lt 20 ]; do i=$((i + 1)); sleep 1; done
if ours_running; then
  die "a @ENGINE@ from $data/versions is still running and is not tracked by this install; stop it first. Nothing was removed"
fi

if [ "$ours_unit" -eq 1 ]; then
  if have_systemd; then systemctl --user disable "$UNIT_NAME" >/dev/null 2>&1 || true; fi
  rm -f "$unit"
  wants=$(dirname "$unit")/default.target.wants/$UNIT_NAME
  if [ -L "$wants" ]; then rm -f "$wants"; fi
  if have_systemd; then systemctl --user daemon-reload || true; fi
fi
rm -f "$pidfile"

for f in @CLI@ @TOOL@; do
  if [ -L "$bindir/$f" ]; then
    case "$(readlink "$bindir/$f")" in "$data"/*) rm -f "$bindir/$f" ;; esac
  fi
done
case "$data" in
  */@DATA_DIR@) [ -d "$data" ] && rm -rf "$data" ;;
esac
if [ "$purge" -eq 1 ]; then
  rm -rf "$base/@STATE_DIR@"
  printf 'removed @PRODUCT@ state\n'
fi
printf 'uninstalled. @REVOKE_NOTE@\n'
