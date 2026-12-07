# Writes the owner step list for one case: the base list, with one change.
import json, sys
base, out, *case = sys.argv[1:]
c = json.load(open(base)); case = case[0] if case else ""
ws = c["workspaces"][0]
if case == "check-compiles": c["checks"].append({"id": "compiles", "cmd": "cargo check --release --locked"})
if case == "dev-clippy": ws["b"] = ["cargo clippy --all-targets --locked -- -D warnings"]
if case == "dev-clippy-script": ws["b"] = ["sh -c 'cargo clippy --all-targets --locked -- -D warnings'"]
if case == "unknown-key": c["rust"] = {}
if case == "test-compiles": ws["tests"] = ["touch src/lib.rs; cargo test --release --locked"]
if case == "git-probe": c["checks"].append({"id": "git-probe", "cmd": "sh tools/provider.sh git-probe"})
json.dump(c, open(out, "w"), indent=1)
