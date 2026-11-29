// NN42 through the real scan runner with a stand-in cargo: which compile commands a stage sends for rows that differ only by --target.
// Rows are shaped as the planner shapes them: the host's own row names its target before `-p` (oneOutput adds it when the row is planned),
// a cross-target row names its target after the crate's flags.
import assert from "node:assert/strict";
import crypto from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { batchKeyParts, fileScanCache, runScans } from "./deterministic-scans.mjs";
import { workspaceManifestDigest } from "./cargo-selection.mjs";
const TARGET_SPLIT_NOTE = "class B targets: ";
import { openClassBHistory } from "./class-a-cache-history.mjs";

const HOST = "x86_64-pc-windows-msvc"; const LINUX = "x86_64-unknown-linux-gnu"; const MAC = "aarch64-apple-darwin";
const TARGETS = [HOST, LINUX, MAC];
const targetsIn = (args) => args.flatMap((a, i) => (a === "--target" ? [args[i + 1]] : []));
const cratesIn = (args) => args.flatMap((a, i) => (a === "-p" ? [args[i + 1]] : []));
const pairKey = (a, b) => [a, b].sort().join(" + ");
const allPairs = (list) => list.flatMap((a, i) => list.slice(i + 1).map((b) => pairKey(a, b))).sort();

test("rows that differ only in their target share a key wherever each names it; another configuration does not", () => {
  const host = batchKeyParts(["clippy", "--profile", "release", "--target", HOST, "--keep-going", "-p", "a", "--no-deps", "--all-targets", "--locked"]);
  const cross = batchKeyParts(["clippy", "--profile", "release", "--keep-going", "-p", "a", "--no-deps", "--all-targets", "--target", LINUX, "--locked"]);
  assert.equal(host.at, 6); assert.equal(cross.at, 4);
  assert.equal(host.target, HOST); assert.equal(cross.target, LINUX);
  assert.deepEqual(host.keyRest, cross.keyRest);
  assert.equal(host.atKey, cross.atKey);
  const other = batchKeyParts(["clippy", "--profile", "release", "--keep-going", "-p", "a", "--all-targets", "--target", LINUX, "--locked"]);
  assert.notDeepEqual(other.keyRest, cross.keyRest);
  const none = batchKeyParts(["test", "-p", "a", "--locked"]);
  assert.equal(none.target, null); assert.equal(none.atKey, none.at); assert.deepEqual(none.keyRest, none.rest);
});

/**
 * Rows for `crates` on `targets`, one configuration. `features({ crates, targets })`: the features the stand-in cargo resolves the shared
 * dependency with for a `cargo tree` naming those crates and targets.
 */
function rig({ features, sub = "clippy", crates = ["a", "b"], targets = TARGETS }) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "rk-target-groups-"));
  fs.writeFileSync(path.join(root, "Cargo.toml"), "[workspace]\nmembers = []\n");
  const calls = [];
  const spawn = async (cmd, args) => {
    calls.push({ cmd, args: [...args] });
    if (args.includes("--version")) return { status: 0, stdout: "cargo 1.98.0 (test)\n", stderr: "" };
    if (args.includes("tree")) {
      const lines = [...cratesIn(args).map((c) => `${c} v0.1.0\t`), `dep v1.0.0\t${features({ crates: cratesIn(args), targets: targetsIn(args) })}`];
      return { status: 0, stdout: `${lines.join("\n")}\n`, stderr: "" };
    }
    const lines = cratesIn(args).map((c) => ({ reason: "compiler-artifact", package_id: `path+file:///x/${c}#${c}@0.1.0`, manifest_path: path.join(root, "Cargo.toml"), target: { name: c, kind: ["lib"] } }));
    lines.push({ reason: "build-finished", success: true });
    return { status: 0, stdout: `${lines.map((l) => JSON.stringify(l)).join("\n")}\n`, stderr: "" };
  };
  const row = (crate, target) => {
    const args = target === HOST
      ? [sub, "--profile", "release", "--target", target, "--keep-going", "-p", crate, "--locked", "--no-deps", "--all-targets", "--message-format=json"]
      : [sub, "--profile", "release", "--keep-going", "-p", crate, "--locked", "--no-deps", "--all-targets", "--target", target, "--message-format=json"];
    const parts = batchKeyParts(args);
    const key = crypto.createHash("sha256").update(JSON.stringify([parts.keyRest, parts.atKey])).digest("hex").slice(0, 16);
    // A doc row carries its own RUSTDOCFLAGS, a cross row its own compiler: neither is anything `cargo tree` reads.
    const env = { CARGO_TARGET_DIR: path.join(root, "target"), ...(sub === "doc" ? { RUSTDOCFLAGS: "-D warnings" } : {}), ...(target === HOST ? {} : { [`CC_${target.replace(/-/g, "_")}`]: `cc-for-${target}` }) };
    return { class: "B", tool: "cargo", env, id: `${sub}:ws:${crate}@${target}`, args, command: `cargo ${args.join(" ")}`, batchable: { key, at: parts.at, crate, unit: `ws:${crate}`, target } };
  };
  const scans = crates.flatMap((c) => targets.map((t) => row(c, t)));
  const plan = { schema: "rightkit.deterministic-scans/1", roots: { contentRoot: root, liveRoot: root }, scans, notes: [], deferred: [], qualifyOwed: [] };
  const store = new Map();
  const cache = { read: (k) => store.get(k) ?? null, write: (k, r) => { store.set(k, { key: k, at: new Date().toISOString(), row: r }); }, digest: (scan) => `d-${scan.id}` };
  const run = () => runScans(plan, { classes: ["B"], classAEarlier: true, jobs: 4, classBJobs: 4, spawn, cache, classBBatching: true });
  const compiles = () => calls.filter((c) => c.args[0] === sub);
  const trees = () => calls.filter((c) => c.args.includes("tree"));
  return { run, calls, compiles, trees, scans, done: () => fs.rmSync(root, { recursive: true, force: true }) };
}
const notesOf = (result) => (result.notes ?? []).filter((n) => n.startsWith(TARGET_SPLIT_NOTE)).map((n) => JSON.parse(n.slice(TARGET_SPLIT_NOTE.length)));
const allPass = (result, r) => assert.deepEqual(result.scans.map((s) => s.status), r.scans.map(() => "pass"), JSON.stringify(result.scans.filter((s) => s.status !== "pass")[0]));
const noRepeatedTree = (r) => { const seen = r.trees().map((c) => c.args.join(" ")); assert.equal(new Set(seen).size, seen.length, `a cargo tree started twice:\n${seen.join("\n")}`); };

// 2026-11-29 (GC-A18; Adrian: "Remove cross machine compilation"): a host plans only its own target, and the runner never names two targets in one command
// nor asks Cargo how features resolve. The tests that judged which targets may share a command (NN42) went with that rule.
test("rows naming different targets are one command per target, each naming every crate, and Cargo is asked to resolve nothing", async () => {
  const r = rig({ features: ({ targets }) => targets.map((t) => `only-${t.split("-")[2] ?? t}`).sort().join(",") });
  try {
    const result = await r.run();
    allPass(result, r);
    assert.equal(r.compiles().length, 3, JSON.stringify(r.compiles().map((c) => c.args)));
    assert.deepEqual(r.compiles().map((c) => targetsIn(c.args).join("+")).sort(), [...TARGETS].sort());
    for (const c of r.compiles()) assert.deepEqual(cratesIn(c.args).sort(), ["a", "b"], "the command of each target names both crates");
    assert.deepEqual(notesOf(result), []);
    assert.equal(r.trees().length, 0, "no cargo tree is started");
  } finally { r.done(); }
});

test("a subcommand the broker takes one --target for (doc) is never given several", async () => {
  const r = rig({ features: () => "std", sub: "doc" });
  try {
    await r.run();
    assert.ok(r.compiles().length >= 3, JSON.stringify(r.compiles().map((c) => c.args)));
    for (const c of r.compiles()) assert.equal(targetsIn(c.args).length, 1);
    noRepeatedTree(r);
  } finally { r.done(); }
});
