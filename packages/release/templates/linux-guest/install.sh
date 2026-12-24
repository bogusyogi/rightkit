#!/bin/sh
set -eu

MARK='@MARK@'
UNIT_NAME=@UNIT@

die() { printf 'install: %s\n' "$*" >&2; exit 1; }

want=""
archive=""
join=1
tokenstdin=0
token=""
while [ $# -gt 0 ]; do
  case "$1" in
    --sha256) [ $# -ge 2 ] || die "--sha256 needs a value"; want=$2; shift 2 ;;
    --no-join) join=0; shift ;;
    --token-stdin) tokenstdin=1; shift ;;
    -h|--help) printf 'usage: sh install.sh --sha256 HASH [--no-join] [--token-stdin] ARCHIVE.tar.gz\n'; exit 0 ;;
    -*) die "unknown option $1" ;;
    *) [ -z "$archive" ] || die "one archive only"; archive=$1; shift ;;
  esac
done
[ -n "$archive" ] || die "missing archive path"
[ -f "$archive" ] || die "no such file: $archive"
[ -n "$want" ] || die "missing --sha256: get the hash from @OWNER@ over a different channel than the download"
want=$(printf '%s' "$want" | tr 'A-F' 'a-f')
case "$want" in
  *[!0-9a-f]*) die "--sha256 is not hex" ;;
esac
[ "${#want}" -eq 64 ] || die "--sha256 must be 64 hex characters"
[ "$(id -u)" -ne 0 ] || die "run as your own user, not root"
[ -n "${HOME:-}" ] || die "HOME is not set"
[ "$tokenstdin" -eq 0 ] || [ "$join" -eq 1 ] || die "--token-stdin and --no-join cannot be combined"

if [ "$tokenstdin" -eq 1 ]; then
  IFS= read -r token || [ -n "$token" ] || die "stdin is empty: expected the guest pass on its first line"
  token=$(printf '%s' "$token" | tr -d '\r')
  case "$token" in
    @PASS_PREFIX@:?*) ;;
    *) die "the first line of stdin is not a @PASS_PREFIX@ pass" ;;
  esac
  case "$token" in
    *[!A-Za-z0-9._:=+/~-]*) die "the first line of stdin is not a @PASS_PREFIX@ pass (unexpected characters)" ;;
  esac
  [ "${#token}" -le 4096 ] || die "the guest pass is too long"
fi

data=${XDG_DATA_HOME:-$HOME/.local/share}/@DATA_DIR@
bindir=$HOME/.local/bin
unitdir=${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user
unit=$unitdir/$UNIT_NAME
pidfile=$data/engine.pid
logfile=$data/engine.log

work=""
stage=""
saved_tty=""
switching=0
prev=""
mode=""

cleanup() {
  if [ -n "$saved_tty" ]; then stty "$saved_tty" </dev/tty 2>/dev/null || true; saved_tty=""; fi
  if [ "$switching" -eq 1 ]; then switching=0; rollback "interrupted" || true; fi
  if [ -n "$stage" ]; then rm -rf "$stage"; fi
  if [ -n "$work" ]; then rm -rf "$work"; fi
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
trap 'exit 129' HUP

have_systemd() {
  command -v systemctl >/dev/null 2>&1 && systemctl --user show-environment >/dev/null 2>&1
}

owned_pid() {
  [ -f "$pidfile" ] || return 1
  pid=$(cat "$pidfile" 2>/dev/null || true)
  case "$pid" in ''|*[!0-9]*) return 1 ;; esac
  exe=$(readlink "/proc/$pid/exe" 2>/dev/null || true)
  case "$exe" in
    "$data"/versions/*/@ENGINE@*) printf '%s\n' "$pid"; return 0 ;;
  esac
  return 1
}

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

stop_engine() {
  if [ -f "$unit" ] && grep -qxF "$MARK" "$unit" && have_systemd; then
    if ! systemctl --user stop "$UNIT_NAME"; then
      printf 'install: systemctl --user stop %s failed\n' "$UNIT_NAME" >&2
      return 1
    fi
    i=0
    while :; do
      as=$(unit_prop ActiveState) || { printf 'install: cannot read ActiveState of %s\n' "$UNIT_NAME" >&2; return 1; }
      case "$as" in
        inactive|failed)
          mp=$(unit_prop MainPID) || { printf 'install: cannot read MainPID of %s\n' "$UNIT_NAME" >&2; return 1; }
          [ "$mp" = 0 ] && break
          ;;
        active|activating|deactivating|reloading) ;;
        *) printf 'install: unknown ActiveState "%s" for %s\n' "$as" "$UNIT_NAME" >&2; return 1 ;;
      esac
      i=$((i + 1))
      if [ $i -ge 30 ]; then printf 'install: %s still %s after 30 s\n' "$UNIT_NAME" "$as" >&2; return 1; fi
      sleep 1
    done
  fi
  if pid=$(owned_pid); then
    kill "$pid" 2>/dev/null || true
    i=0
    while [ $i -lt 20 ] && kill -0 "$pid" 2>/dev/null; do i=$((i + 1)); sleep 1; done
    if kill -0 "$pid" 2>/dev/null; then
      printf 'install: engine pid %s (ours) did not stop\n' "$pid" >&2
      return 1
    fi
    rm -f "$pidfile"
  fi
  i=0
  while ours_running && [ $i -lt 20 ]; do i=$((i + 1)); sleep 1; done
  if ours_running; then
    printf 'install: a @ENGINE@ from %s/versions is still running and is not tracked by this install; stop it first\n' "$data" >&2
    return 1
  fi
  return 0
}

ver_matches() {
  [ -d "$ver" ] && [ ! -L "$ver" ] || return 1
  me=$(id -u)
  [ -n "$(find "$ver" -maxdepth 0 -user "$me" ! -perm -g+w ! -perm -o+w)" ] || return 1
  [ "$(find "$ver" -mindepth 1 | wc -l | tr -d ' ')" -eq 4 ] || return 1
  for f in @CLI@ @TOOL@ @ENGINE@ @CONTEXT@; do
    [ -f "$ver/$f" ] && [ ! -L "$ver/$f" ] || return 1
    cmp -s "$ver/$f" "$stage/$f" || return 1
    [ -n "$(find "$ver/$f" -maxdepth 0 -user "$me" -perm -u+x ! -perm -g+w ! -perm -o+w)" ] || return 1
  done
}

install_version() {
  if ver_matches; then rm -rf "$stage"; stage=""; return 0; fi
  if [ -e "$ver" ] || [ -L "$ver" ]; then
    printf 'install: existing %s differs from the verified archive; replacing it\n' "$ver" >&2
    old=$ver.old.$$
    mv "$ver" "$old"
    if mv "$stage" "$ver"; then stage=""; rm -rf "$old"
    else mv "$old" "$ver"; die "could not place the verified files at $ver"; fi
  else
    mv "$stage" "$ver"; stage=""
  fi
}

point_current() {
  ln -sfn "$1" "$data/current.new"
  mv -T "$data/current.new" "$data/current" 2>/dev/null || { rm -f "$data/current"; ln -sfn "$1" "$data/current"; }
}

start_engine() {
  if have_systemd; then
    mkdir -p "$unitdir"
    esc=$(printf '%s' "$data" | sed 's/%/%%/g')
    cat > "$unit.new" <<UNIT
$MARK
[Unit]
Description=@PRODUCT@ engine (guest)

[Service]
ExecStart="$esc/current/@ENGINE@" --resident
Restart=on-failure
RestartSec=5

[Install]
WantedBy=default.target
UNIT
    mv -f "$unit.new" "$unit"
    systemctl --user daemon-reload
    systemctl --user enable "$UNIT_NAME" >/dev/null 2>&1
    systemctl --user restart "$UNIT_NAME"
    mode=systemd
  else
    nohup "$data/current/@ENGINE@" --resident >"$logfile" 2>&1 &
    printf '%s\n' "$!" > "$pidfile"
    mode="nohup"
  fi
}

probe() {
  "$data/current/@CLI@" device relay-id >"$work/probe.out" 2>"$work/probe.err" &
  pp=$!
  i=0
  while [ $i -lt 20 ] && kill -0 "$pp" 2>/dev/null; do i=$((i + 1)); sleep 1; done
  if kill -0 "$pp" 2>/dev/null; then
    kill "$pp" 2>/dev/null || true
    sleep 1
    kill -9 "$pp" 2>/dev/null || true
    wait "$pp" 2>/dev/null || true
    printf 'probe timed out after 20 s\n' >"$work/probe.err"
    return 1
  fi
  wait "$pp"
}

wait_ready() {
  deadline=$(( $(date +%s) + 90 ))
  while [ "$(date +%s)" -lt "$deadline" ]; do
    if probe; then return 0; fi
    if [ "$mode" = nohup ] && ! owned_pid >/dev/null; then
      printf 'install: engine exited at start; see %s\n' "$logfile" >&2
      return 1
    fi
    sleep 2
  done
  printf 'install: engine did not answer within 90 s (last probe: %s)\n' "$(tail -n 1 "$work/probe.err" 2>/dev/null || true)" >&2
  return 1
}

rollback() {
  printf 'install: %s; rolling back\n' "$1" >&2
  if ! stop_engine; then printf 'install: old engine did not stop; leaving files as they are\n' >&2; return 1; fi
  if [ -n "$prev" ] && [ -d "$prev" ]; then
    point_current "$prev"
    start_engine || true
    if wait_ready; then printf 'install: previous version restored: %s\n' "$prev" >&2
    else printf 'install: previous version restored but its engine is not answering\n' >&2; fi
  else
    rm -f "$data/current"
    if [ -f "$unit" ] && grep -qxF "$MARK" "$unit"; then
      if have_systemd; then systemctl --user disable "$UNIT_NAME" >/dev/null 2>&1 || true; fi
      rm -f "$unit"
    fi
  fi
}

for f in @CLI@ @TOOL@; do
  if [ -e "$bindir/$f" ] || [ -L "$bindir/$f" ]; then
    if [ -L "$bindir/$f" ]; then
      case "$(readlink "$bindir/$f")" in
        "$data"/*) ;;
        *) die "$bindir/$f is not ours (it points outside $data); move it first" ;;
      esac
    else
      die "$bindir/$f exists and is not ours; move it first"
    fi
  fi
done
if [ -e "$unit" ] && ! grep -qxF "$MARK" "$unit"; then
  die "$unit exists and was not written by this installer; move it first"
fi

umask 077
work=$(mktemp -d "${TMPDIR:-/tmp}/@TMP_PREFIX@.XXXXXX")
cp -- "$archive" "$work/a.tar.gz"
if command -v sha256sum >/dev/null 2>&1; then
  got=$(sha256sum "$work/a.tar.gz" | cut -d ' ' -f 1)
elif command -v shasum >/dev/null 2>&1; then
  got=$(shasum -a 256 "$work/a.tar.gz" | cut -d ' ' -f 1)
else
  die "need sha256sum or shasum"
fi
[ "$got" = "$want" ] || die "SHA-256 mismatch (got $got): do not install this file"

names=$(tar -tf "$work/a.tar.gz") || die "cannot list archive"
long=$(tar -tvf "$work/a.tar.gz") || die "cannot list archive"
set -f
for e in $names; do
  case "$e" in
    @CLI@|@TOOL@|@ENGINE@|@CONTEXT@|install.sh|uninstall.sh|./@CLI@|./@TOOL@|./@ENGINE@|./@CONTEXT@|./install.sh|./uninstall.sh) ;;
    *) die "unexpected archive entry: $e" ;;
  esac
done
set +f
count=$(printf '%s\n' "$names" | wc -l | tr -d ' ')
[ "$(printf '%s\n' "$long" | wc -l | tr -d ' ')" -eq "$count" ] || die "unexpected archive listing"
[ "$(printf '%s\n' "$long" | cut -c 1 | sort -u)" = "-" ] || die "archive holds a non-regular entry"
flat=$(printf '%s\n' "$names" | sed 's|^\./||')
[ "$(printf '%s\n' "$flat" | sort | uniq -d | wc -l | tr -d ' ')" -eq 0 ] || die "archive repeats an entry"
printf '%s\n' "$flat" | grep -qx '@CLI@' || die "archive lacks @CLI@"
printf '%s\n' "$flat" | grep -qx '@TOOL@' || die "archive lacks @TOOL@"
printf '%s\n' "$flat" | grep -qx '@ENGINE@' || die "archive lacks @ENGINE@"
printf '%s\n' "$flat" | grep -qx '@CONTEXT@' || die "archive lacks @CONTEXT@"

mkdir -p "$data/versions" "$bindir"
stage=$(mktemp -d "$data/versions/.stage.XXXXXX")
tar -xf "$work/a.tar.gz" -C "$stage" --no-same-owner --no-same-permissions
newuninst=""
uninst_failed=0
if [ -f "$stage/uninstall.sh" ] && [ ! -L "$stage/uninstall.sh" ]; then
  if ! { cp "$stage/uninstall.sh" "$work/uninstall.sh" && chmod 0755 "$work/uninstall.sh"; }; then
    die "cannot hold the bundle's uninstall.sh in $work; nothing installed and the guest pass was not used"
  fi
  newuninst=$work/uninstall.sh
fi
rm -f "$stage/install.sh" "$stage/uninstall.sh"
for f in @CLI@ @TOOL@ @ENGINE@ @CONTEXT@; do
  [ -f "$stage/$f" ] && [ ! -L "$stage/$f" ] || die "$f is not a regular file"
  chmod 0755 "$stage/$f"
done
ver=$data/versions/$got

if [ -L "$data/current" ]; then prev=$(readlink "$data/current"); fi
stop_engine || die "the running engine did not stop; nothing was changed and the pass was not used"
switching=1
install_version
point_current "$ver"
start_engine
if ! wait_ready; then
  switching=0
  rollback "new engine not ready"
  die "engine from $ver is not answering; nothing was joined and the pass was not used"
fi
switching=0
ln -sf "$data/current/@CLI@" "$bindir/@CLI@"
ln -sf "$data/current/@TOOL@" "$bindir/@TOOL@"
if [ -n "$newuninst" ]; then
  if cp "$newuninst" "$data/uninstall.sh.new" && chmod 0755 "$data/uninstall.sh.new" && mv -f "$data/uninstall.sh.new" "$data/uninstall.sh"; then :
  else uninst_failed=1; rm -f "$data/uninstall.sh.new"; fi
else
  printf 'note: the bundle has no uninstall.sh; no uninstaller was saved\n'
fi
printf 'installed %s (engine via %s, verified answering)\n' "$ver" "$mode"
if [ "$uninst_failed" -eq 1 ]; then
  printf 'install: FAILED to save the uninstaller: @PRODUCT@ is installed and running, but %s/uninstall.sh could not be written; the guest pass was not used.\n  To remove @PRODUCT@ later, run the bundle'"'"'s uninstall.sh (tar -xf %s uninstall.sh && sh uninstall.sh).\n' "$data" "$archive" >&2
  exit 1
fi
if [ "$mode" = nohup ]; then
  printf 'note: no systemd --user session; the engine runs for this login only. Add to login autostart:\n  %s/current/@ENGINE@ --resident\n' "$data"
fi
case ":$PATH:" in *":$bindir:"*) ;; *) printf 'note: add %s to PATH\n' "$bindir" ;; esac

[ "$join" -eq 1 ] || { printf 'skipped join; run: @CLI@ device join -   (paste the pass on stdin)\n'; exit 0; }

if [ "$tokenstdin" -eq 0 ]; then
  [ -r /dev/tty ] || die "no terminal to read the guest pass from; run again from a terminal, or pass --token-stdin with the pass on stdin"
  saved_tty=$(stty -g </dev/tty)
  printf 'Paste the guest pass (hidden), then Enter: ' >/dev/tty
  stty -echo </dev/tty
  IFS= read -r token </dev/tty || die "could not read the guest pass"
  stty "$saved_tty" </dev/tty 2>/dev/null || true
  saved_tty=""
  printf '\n' >/dev/tty
  [ -n "$token" ] || die "empty guest pass"
fi
printf '%s\n' "$token" | "$bindir/@CLI@" device join -
unset token
printf '@APPROVE_NOTE@\n'
