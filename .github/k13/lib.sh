# Helpers for .github/workflows/k13-lto-bench.yml (measurement only, bogusyogi/orthic#32). Sourced, never run.
now() { node -e 'process.stdout.write((Date.now()/1000).toFixed(3))'; }
el() { node -e "process.stdout.write(($2-$1).toFixed(${3:-1}))"; }
OUT="$RUNNER_TEMP/k13"; mkdir -p "$OUT"; LOG="$OUT/results.txt"; : > "$LOG"
EXE=membrane; [ "$RUNNER_OS" = Windows ] && EXE=membrane.exe
t() { local s e rc; s=$(now); cargo build --release --locked -p rightkit-context --bin membrane >> "$OUT/cargo-$1.log" 2>&1; rc=$?; e=$(now); printf '%s %s rc=%s %s s\n' "$1" "$2" "$rc" "$(el $s $e)" | tee -a "$LOG"; [ $rc = 0 ] || tail -30 "$OUT/cargo-$1.log"; }
size_of() { echo "$1 size $(wc -c < "$CARGO_TARGET_DIR/release/$EXE") bytes" | tee -a "$LOG"; }
# The fixed workload repository: six crates at this commit. Extracted from inside the folder, so tar never sees a
# drive-letter path (GNU tar reads "D:" as a remote host).
make_wl() {
  WL="$OUT/wl"; mkdir -p "$WL"
  git archive HEAD crates/rightkit-context-runtime crates/rightkit-context crates/rightkit-memory-core crates/rightkit-memory-store crates/rightkit-memory-client crates/rightkit-agent-coding-tools > "$OUT/wl.tar"
  ( cd "$WL" && tar -xf ../wl.tar )
  git -C "$WL" init -q && git -C "$WL" add -A && git -C "$WL" -c user.email=k13@bench -c user.name=k13 commit -qm wl
}
wl_prep() { H="$OUT/h-$1"; rm -rf "$H"; mkdir -p "$H/d" "$H/c" "$H/k" "$H/l" "$H/r"; git -C "$WL" clean -qfdx; }
wl_run() {
  local s e rc; wl_prep $1; s=$(now)
  ( cd "$WL" && HOME="$H" USERPROFILE="$H" LOCALAPPDATA="$H/l" APPDATA="$H/r" XDG_DATA_HOME="$H/d" XDG_CONFIG_HOME="$H/c" XDG_CACHE_HOME="$H/k" "$OUT/membrane-$1-$EXE" blueprint build --deadline-ms 300000 > "$OUT/wl-$1-$2.json" 2> "$OUT/wl-$1-$2.err" ); rc=$?
  e=$(now); printf 'workload %s run%s rc=%s %s s %s\n' "$1" "$2" "$rc" "$(el $s $e 2)" "$(head -c 120 "$OUT/wl-$1-$2.json" | tr -d '\n')" | tee -a "$LOG"
}
# Peak resident memory of one extra workload run: the child's ru_maxrss from wait4 on Linux and macOS, the process's own
# PeakWorkingSet64 (read until it exits) on Windows.
wl_peak() {
  local kb=""; wl_prep $1
  case "$RUNNER_OS" in
    Linux|macOS) kb=$(cd "$WL" && HOME="$H" XDG_DATA_HOME="$H/d" XDG_CONFIG_HOME="$H/c" XDG_CACHE_HOME="$H/k" python3 -c '
import os, subprocess, sys
p = subprocess.Popen(sys.argv[1:], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
_, _, ru = os.wait4(p.pid, 0)
print(ru.ru_maxrss // (1024 if sys.platform == "darwin" else 1))' "$OUT/membrane-$1-$EXE" blueprint build --deadline-ms 300000) ;;
    Windows)
      kb=$(cd "$WL" && HOME="$H" USERPROFILE="$H" LOCALAPPDATA="$H/l" APPDATA="$H/r" K13_EXE="$(cygpath -w "$OUT/membrane-$1-$EXE")" pwsh -NoProfile -Command '
        $p = Start-Process -FilePath $env:K13_EXE -ArgumentList "blueprint","build","--deadline-ms","300000" -PassThru -NoNewWindow -RedirectStandardOutput "k13peak.out" -RedirectStandardError "k13peak.err"
        $peak = 0; while (-not $p.HasExited) { try { $p.Refresh(); if ($p.PeakWorkingSet64 -gt $peak) { $peak = $p.PeakWorkingSet64 } } catch {}; Start-Sleep -Milliseconds 25 }
        [int]($peak / 1024)') ;;
  esac
  echo "workload $1 peak-rss ${kb} KiB" | tee -a "$LOG"
}
