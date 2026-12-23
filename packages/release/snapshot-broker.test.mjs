// Item 7 rows 7.10, 7.20 and 7.24 (decision C) on a broker host: cargo reached by tests goes through the runtime wrapper's broker
// mode, one carried request per call, every call in the gate-owned ledger, and the scan fails on any refused or unverified call
// even when the test ignores cargo's exit status.
//
// Evidence labels. There is no simulated broker in this file. "real broker:" titles run the installed RustRight client against an isolated instance of the installed
// broker (test-support/real-broker.mjs) and assert on what it answers. "data:" titles call the real production functions with constructed inputs (a recording spawn,
// argv, wire-shaped lease answers, plain directories) and are NOT broker evidence. A call here never reaches a snapshot the broker holds (the snapshot is a plain
// directory under the instance's data root, not one the production sync made), so the real broker never answers a verified result: nothing below claims one.
import "./test-support/broker-guard.mjs";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { spawnSync } from "./background-process.mjs";
import { fileURLToPath } from "node:url";
import { appendLedger, readLedger, scanTokenOf, unclaimedLedgers } from "./cargo-ledger.mjs";
import { decideCargoInvocation, locateWorkspaceByWalk } from "./cargo-target-shim.mjs";
const WORKSPACES = {
  "Cargo.toml": '[workspace]\nmembers = ["crates/a"]\n', "crates/a/Cargo.toml": '[package]\nname = "a"\nversion = "0.1.0"\n', "crates/a/src/lib.rs": "\n",
  "native/Cargo.toml": '[workspace]\nmembers = []\n[package]\nname = "b"\nversion = "0.1.0"\n', "native/src/lib.rs": "\n",
};
const writeTree = (root, files) => { for (const [rel, body] of Object.entries(files)) { const f = path.join(root, rel); fs.mkdirSync(path.dirname(f), { recursive: true }); fs.writeFileSync(f, body); } };
const tmpRoot = (t, prefix = "rk-sb-") => { const d = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), prefix))); t.after(() => fs.rmSync(d, { recursive: true, force: true, maxRetries: 20, retryDelay: 100 })); return d; };

/** Plain checkout and snapshot directories (two Cargo workspaces, the root and `native`). */
function hostDirs(t) {
  const root = tmpRoot(t);
  const checkout = path.join(root, "checkout"); const snapshot = path.join(root, "data", "snapshots", "0123456789abcdef");
  writeTree(checkout, WORKSPACES); writeTree(snapshot, WORKSPACES);
  return { root, checkout, snapshot };
}
test("data: [7.10] the ledger itself: unfinished and unreadable records fail, a later record replaces an earlier one, and a call that cannot be recorded does not run", (t) => {
  const dir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "rk-ledger-"))); t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const token = scanTokenOf("x");
  assert.deepEqual(readLedger(dir, token), { entries: [], problems: [] });
  appendLedger(dir, token, { id: "1", mode: "direct", cwd: "/w", argv: ["build"], status: "pending" });
  assert.match(readLedger(dir, token).problems[0], /never completed.*unverified/);
  appendLedger(dir, token, { id: "1", mode: "direct", cwd: "/w", argv: ["build"], status: "ran", exit: 0 });
  assert.deepEqual(readLedger(dir, token).problems, [], "completed");
  appendLedger(dir, token, { id: "2", mode: "direct", cwd: "/w", argv: ["clean"], status: "refused", code: "RK_CARGO_UNBOUND_COMMAND", message: "no" });
  assert.match(readLedger(dir, token).problems[0], /cargo clean \(from \/w\) was refused \(RK_CARGO_UNBOUND_COMMAND\): no/);
  fs.appendFileSync(path.join(dir, `${token}.jsonl`), "{ broken\n");
  assert.ok(readLedger(dir, token).problems.some((p) => /unreadable ledger record/.test(p)));
  assert.deepEqual(unclaimedLedgers(dir, new Set()), [token]); assert.deepEqual(unclaimedLedgers(dir, new Set([token])), []);
  // A map whose ledger directory cannot be written: the wrapper refuses before it runs anything.
  const shim = path.join(dir, "map");
  fs.writeFileSync(shim, JSON.stringify({ schema: "rightkit.cargo-target-shim/3", mode: "direct", realCargo: "/nonexistent/cargo", shim: "/x", ledgerDir: path.join(dir, "ledger-file", "x"), workspaces: {} }));
  fs.writeFileSync(path.join(dir, "ledger-file"), "a file, not a directory");
  const r = spawnSync(process.execPath, [fileURLToPath(new URL("./cargo-target-shim.mjs", import.meta.url)), "--map", shim, "--", "build"], { encoding: "utf8", env: { ...process.env, NODE_OPTIONS: "" } });
  assert.equal(r.status, 101); assert.match(r.stderr, /RK_CARGO_LEDGER_ERROR: the call cannot be recorded/);
});
test("data: [7.24] broker-mode decisions: the workspace's counterpart in the checkout, no output variable, and --manifest-path, --target-dir, redirects and unbound commands refused with their codes", (t) => {
  const fx = hostDirs(t);
  const map = { mode: "broker", shim: "/gate/bin/cargo", workspaces: { [fx.snapshot]: fx.checkout, [path.join(fx.snapshot, "native")]: path.join(fx.checkout, "native") } };
  const locate = (manifest, cwd) => locateWorkspaceByWalk(manifest, cwd);
  const decide = (args, cwd) => decideCargoInvocation({ args, cwd, env: { PATH: "/bin" }, map, locate, exists: () => false });
  const a = decide(["test", "--locked", "-p", "a"], path.join(fx.snapshot, "crates", "a"));
  assert.equal(a.exec.checkoutWorkspace, fx.checkout); assert.equal(a.exec.workspace, fx.snapshot);
  assert.equal(a.exec.env.CARGO_TARGET_DIR, undefined); assert.equal(a.exec.env.CARGO_BUILD_TARGET_DIR, undefined, "the broker pins the output; the gate passes no output path");
  assert.equal(decide(["build"], path.join(fx.snapshot, "native", "src")).exec.checkoutWorkspace, path.join(fx.checkout, "native"));
  assert.equal(decide(["build", "--manifest-path", "x/Cargo.toml"], fx.snapshot).refuse?.code, "RK_CARGO_BROKER_MANIFEST_PATH");
  assert.equal(decide(["build", "--target-dir", path.join(fx.root, "t")], fx.snapshot).refuse?.code, "RK_CARGO_REDIRECT");
  assert.equal(decide(["--config", "build.target-dir='x'", "build"], fx.snapshot).refuse?.code, "RK_CARGO_REDIRECT");
  assert.equal(decide(["clean"], fx.snapshot).refuse?.code, "RK_CARGO_UNBOUND_COMMAND");
  assert.equal(decide(["tree"], fx.snapshot).refuse?.code, "RK_CARGO_UNBOUND_COMMAND", "tree needs --locked");
  assert.equal(decide(["build"], path.join(fx.root, "checkout", "crates", "a")).refuse?.code, "RK_CARGO_UNBOUND_WORKSPACE", "the checkout's own directory is not a workspace the gate's snapshot compile resolved");
  assert.equal(decide(["--version"], fx.root).exec.workspace, undefined, "a call that reads no workspace is passed through");
});
test("data: [M8-M11] broker-mode wrapper: metadata, deny, audit and fmt are carried only in the broker's exact shapes; aliases are expanded before classification and sending; help, --list and every other uncarried call inside the snapshot are refused", (t) => {
  const fx = hostDirs(t);
  const abs = (name) => path.join(fx.root, name);
  fs.writeFileSync(abs("deny.toml"), ""); fs.writeFileSync(abs("meta.json"), "{}"); fs.mkdirSync(abs("advisory-db"));
  const map = { mode: "broker", shim: "/gate/bin/cargo", workspaces: { [fx.snapshot]: fx.checkout }, broker: { snapshot: { path: fx.snapshot }, checkout: fx.checkout } };
  const locate = (manifest, cwd) => locateWorkspaceByWalk(manifest, cwd);
  const decide = (args, cwd = fx.snapshot, exists = () => true) => decideCargoInvocation({ args, cwd, env: { PATH: "/bin" }, map, locate, exists });
  const SHAPE = "RK_CARGO_BROKER_READ_ONLY_SHAPE";
  // metadata: --no-deps, --locked --offline, --frozen (and the broker's other pinned forms); nothing added, nothing else carried.
  for (const args of [["metadata", "--no-deps"], ["metadata", "--no-deps", "--format-version", "1"], ["metadata", "--locked", "--offline"], ["metadata", "--frozen"], ["metadata", "--frozen", "--format-version", "1"], ["metadata", "--locked"]]) {
    const r = decide(args);
    assert.deepEqual(r.exec?.args, args, `${args.join(" ")}: carried as given`);
  }
  for (const args of [["metadata"], ["metadata", "--format-version", "1"], ["metadata", "--offline"], ["metadata", "--format-version", "2", "--no-deps"], ["metadata", "--no-deps", "--no-deps"], ["metadata", "--locked", "--features", "x"], ["--locked", "metadata"], ["+stable", "metadata", "--no-deps"], ["metadata", "--no-deps", "--", "x"]]) {
    assert.equal(decide(args).refuse?.code, SHAPE, `${args.join(" ")} is refused`);
  }
  // deny and audit and fmt: the exact shapes snapshot-metadata.mjs carriedScanRefusal uses.
  assert.ok(decide(["deny", "--frozen", "--metadata-path", abs("meta.json"), "--config", abs("deny.toml"), "check"]).exec);
  assert.ok(decide(["deny", "check"], fx.snapshot, () => true).refuse, "deny without --locked or --frozen is still refused by the wrapper's lock rule");
  assert.equal(decide(["deny", "--frozen", "--config", "deny.toml", "check"]).refuse?.code, SHAPE, "a relative path is not carried");
  assert.equal(decide(["deny", "--frozen", "check", "--all-features"]).refuse?.code, SHAPE, "nothing after check");
  assert.equal(decide(["deny", "--frozen", "--graph", "x", "check"]).refuse?.code, SHAPE);
  assert.ok(decide(["audit", "--db", abs("advisory-db"), "--no-fetch"]).exec);
  for (const args of [["audit"], ["audit", "--no-fetch"], ["audit", "--db", abs("advisory-db")], ["audit", "--db", "advisory-db", "--no-fetch"], ["audit", "--db", abs("advisory-db"), "--no-fetch", "--deny", "warnings"]]) assert.equal(decide(args).refuse?.code, SHAPE, args.join(" "));
  assert.ok(decide(["fmt", "--all", "--check"]).exec); assert.ok(decide(["fmt", "-p", "a", "--check"]).exec);
  for (const args of [["fmt", "--check"], ["fmt", "-p", "a"], ["fmt", "--all", "--check", "--", "--edition", "2021"], ["fmt", "-p", "a", "--check", "--all"], ["fmt", "--check", "--all"]]) assert.ok(decide(args).refuse, `${args.join(" ")} is refused`);
  assert.equal(decide(["fmt", "--check", "--all"]).refuse?.code, SHAPE, "fmt --check --all is not the broker's order");
  // Aliases: b, c, t, r, d are expanded before the classification and before sending (the signed argv is the one sent); other words are untouched.
  for (const [alias, full] of [["b", "build"], ["c", "check"], ["t", "test"], ["r", "run"], ["d", "doc"]]) {
    const r = decide([alias, "--locked", "-p", "a"]);
    assert.deepEqual(r.exec?.args, [full, "--locked", "-p", "a"], `${alias} is sent as ${full}`);
    // GB-01: RustRight's normalisation refuses a `+toolchain` of a managed request (RK_REDIRECT_REFUSED), so the wrapper refuses it first and sends nothing.
    assert.equal(decide(["+stable", alias]).refuse?.code, "RK_REDIRECT_REFUSED", `+stable ${alias} is a redirect at the broker: it is not sent`);
    assert.deepEqual(decide(["--color", "always", alias]).exec?.args, ["--color", "always", full]);
  }
  assert.deepEqual(decide(["test", "--", "t"]).exec?.args, ["test", "--", "t"], "an argument after -- is not an alias");
  assert.deepEqual(decide(["build", "t"]).exec?.args, ["build", "t"], "only the subcommand is expanded");
  assert.equal(decide(["x"]).refuse?.code, "RK_CARGO_UNBOUND_COMMAND");
  // The alias is also unchanged in the direct (Linux) mode: the real cargo expands it itself.
  assert.deepEqual(decideCargoInvocation({ args: ["b"], cwd: fx.snapshot, env: {}, map: { shim: "/gate/bin/cargo", workspaces: { [fx.snapshot]: fx.checkout } }, locate, exists: () => true }).exec.args, ["b"]);
  // Uncarried calls inside the snapshot: only the broker's version probes. help, --list, no subcommand, `+toolchain --version` are refused there.
  for (const args of [["--version"], ["-V"], ["version"], ["-vV"], ["-Vv"], ["--version", "--verbose"], ["-V", "--verbose"], ["-v", "-V"]]) assert.ok(decide(args).exec && decide(args).exec.workspace === undefined, `${args.join(" ")} is a probe`);
  for (const args of [["help"], ["help", "build"], ["--list"], [], ["--help"], ["+stable", "--version"], ["-V", "-V"], ["version", "--verbose"], ["--explain", "E0001"]]) {
    assert.equal(decide(args).refuse?.code, "RK_CARGO_BROKER_UNCARRIED", `${args.join(" ") || "(no arguments)"} is refused inside the snapshot`);
  }
  assert.ok(decide(["--version", "extra"]).refuse, "a version flag with a word after it is not a probe (cargo reads `extra` as a command)");
  assert.ok(decide(["help"], fx.root).exec, "outside the snapshot nothing is in the snapshot's way: the wrapper does not refuse it");
  assert.ok(decide(["--list"], fx.root).exec);
  // The ledger/argv the wrapper sends is what it decided: nothing is added silently (the alias is the one rewrite, and it is the sent argv).
  assert.deepEqual(decide(["metadata", "--no-deps"]).exec.args, ["metadata", "--no-deps"]);
});
