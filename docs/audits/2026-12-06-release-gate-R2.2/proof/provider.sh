#!/bin/sh
# Stand-in for the designed RightKit commands, so the real gate can run the shape.
case "$1" in
  scan) echo "scan $2: $(($# - 2)) file(s), started in $(pwd)"; env | grep '^GATE_' | sort ;;
  steps) echo "steps $2 $3 $4" ;;
  package)
    mkdir -p "$GATE_TARGET_DIR/sealed" && cp "$GATE_TARGET_DIR/release/toy" "$GATE_TARGET_DIR/sealed/toy"
    env | grep '^GATE_\|^CARGO_TARGET_DIR\|^RUSTC_WRAPPER' | sort ;;
  git-probe)
    echo "git rev-parse HEAD equals GATE_COMMIT: $([ "$(git rev-parse HEAD)" = "$GATE_COMMIT" ] && echo yes || echo no)"
    echo "tracked files: $(git ls-files | wc -l | tr -d ' ')"
    echo "git status is clean: $([ -z "$(git status --porcelain)" ] && echo yes || echo no)" ;;
esac
