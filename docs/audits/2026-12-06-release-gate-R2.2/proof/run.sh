#!/bin/sh
# Runs the designed step-list shape through the real Go gate, on a toy Rust crate.
# Usage: sh run.sh <folder holding the Go gate's *.go files> [work folder]
# Needs: go, git, cargo with clippy and rustfmt. Touches nothing outside the work folder.
set -u
SRC=${1:?give the folder holding the gate source}
WORK=${2:-$(mktemp -d)}
HERE=$(cd "$(dirname "$0")" && pwd)
mkdir -p "$WORK/build" "$WORK/app/src" "$WORK/app/tools" "$WORK/home/owner"
cp "$SRC"/*.go "$WORK/build/" && cd "$WORK/build" && { [ -f go.mod ] || go mod init gate >/dev/null 2>&1; } && GOPROXY=off go build -o gate . || exit 9
G="$WORK/build/gate"; export GATE_HOME="$WORK/home"
cd "$WORK/app" || exit 9
printf '[package]\nname = "toy"\nversion = "0.1.0"\nedition = "2021"\n' > Cargo.toml
printf 'pub fn add(a: u32, b: u32) -> u32 {\n    a + b\n}\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn adds() {\n        assert_eq!(super::add(2, 2), 4);\n    }\n}\n' > src/lib.rs
printf 'fn main() {\n    println!("{}", toy::add(1, 2));\n}\n' > src/main.rs
cp "$HERE/provider.sh" tools/provider.sh
printf 'target\n' > .gitignore
cargo generate-lockfile >/dev/null 2>&1
git init -q -b main . && git add -A && git -c user.name=proof -c user.email=proof@example.invalid commit -q -m toy
list() { python3 -I "$HERE/list.py" "$HERE/toy-step-list.json" "$GATE_HOME/owner/app.json" "$@"; }
show() { sed -e "s#$WORK#<work>#g" -e 's/[0-9]\{20\}-[0-9a-f]\{6\}/<job>/g' -e 's/([0-9.]* s)//' -e 's/  [0-9.]* s  /  /' | cut -c1-200 | head -"${N:-40}"; }
case_() { echo; echo "=== $1"; shift; "$@" > "$WORK/out.txt" 2>&1; code=$?; show < "$WORK/out.txt"; echo "exit code: $code"; }
N=20 list;                       case_ "1. The designed shape, first run (checks, b, build, package, tests)" "$G" ci . --to package
echo; echo "--- what a Class A check saw"; cat "$GATE_HOME"/logs/checks/*/*/secret-scan.log | grep -v REFUSAL | show
echo; echo "--- what the package step saw"; cat "$GATE_HOME"/jobs/*/04-package-1.log | grep -v REFUSAL | show
echo; echo "--- where the declared output was stored"; (cd "$GATE_HOME" && find artifacts -type f | sed 's#artifacts/[0-9a-f]*#artifacts/<step key>#' | sort)
N=6 ;                            case_ "2. Same commit again: everything is reused" "$G" ci . --to package
list check-compiles; N=9;        case_ "3. A Class A check that tries to compile" "$G" ci . --to check
list dev-clippy; N=5;            case_ "4. A Class B step without --release" "$G" ci . --to b
N=9;                             case_ "4b. The same, asked with --json (plain output of gate ci drops the problem lines)" "$G" ci . --to b --json
list dev-clippy-script; N=12;    case_ "5. The same, hidden inside a script" "$G" ci . --to b
list unknown-key; N=9;           case_ "6. A key the gate does not know (as in ci/gate.config.json)" "$G" ci . --to check --json
list test-compiles; N=14;        case_ "7. A test step that changes a source file and compiles" "$G" ci . --to build
list git-probe; N=3;             case_ "8. git inside a check's copy of the commit" "$G" ci . --to check
N=6; cat "$GATE_HOME"/logs/checks/*/*/git-probe.log | show
list; N=3;                       case_ "9. gate run when no gate service is running" "$G" run . --to check
