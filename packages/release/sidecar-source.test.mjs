import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";
import { sidecarSourceDirs, sidecarSourceKey, treeScopedStaging, webBuildCacheList } from "./bin/rightkit-gate.mjs";
import { isRememberedRead } from "./deterministic-scans.mjs";

const C = "c".repeat(40);
function gitOf(tree) {
  const oid = (s) => Buffer.from(s).toString("hex").padEnd(40, "0").slice(0, 40);
  const blobs = new Map(Object.values(tree).map((s) => [oid(s), s]));
  return (...a) => {
    if (a[0] === "ls-tree") return { status: 0, stdout: Object.entries(tree).map(([p, s]) => `100644 blob ${oid(s)}\t${p}`).join("\0") + "\0" };
    if (a[0] === "cat-file") return blobs.has(a[2]) ? { status: 0, stdout: blobs.get(a[2]) } : { status: 128, stdout: "" };
    return { status: 1, stdout: "" };
  };
}
const engine = '[package]\nname = "engine"\n[lib]\npath = "src/lib.rs"\n[dependencies]\nshared = { path = "../shared" }\n';
const base = {
  "app/right-release.config.mjs": "export default {}",
  "app/engine/Cargo.toml": engine, "app/engine/src/lib.rs": "pub fn a() {}", "app/engine/Cargo.lock": "lock",
  "app/shared/Cargo.toml": '[package]\nname = "shared"\n', "app/shared/src/lib.rs": "pub fn s() {}",
  "rk/crates/rk-leaf/Cargo.toml": '[package]\nname = "rk-leaf"\n', "rk/crates/rk-leaf/src/lib.rs": "pub fn leaf() {}",
  "rust-toolchain.toml": "[toolchain]\nchannel = \"1.99\"\n",
};
const result = { files: [{ kind: "cargo-bin", package: "engine", path: "src-tauri/binaries/engine.exe" }] };
const keyOf = (tree, over = {}) => { const git = gitOf(tree); const dirs = sidecarSourceDirs({ git, commit: C, result }); return sidecarSourceKey({ git, commit: C, config: "app/right-release.config.mjs", target: "host", mode: "release", dirs, env: {}, gateIdentity: "g", toolchains: [["stable", 1, 1]], ...over }); };

test("the sources are the staged package's crate and its path dependencies, never a [lib] or [[bin]] source path", () => {
  assert.deepEqual(sidecarSourceDirs({ git: gitOf(base), commit: C, result }), ["app/engine", "app/shared"]);
});
test("the key holds for an edit elsewhere and changes for an edit the sidecar reads", () => {
  const k = keyOf(base);
  assert.equal(keyOf({ ...base, "rk/crates/rk-leaf/src/lib.rs": "pub fn leaf() { 1; }" }), k, "an edit in another workspace leaves the key");
  for (const [file, body] of [["app/engine/src/lib.rs", "pub fn b() {}"], ["app/shared/src/lib.rs", "pub fn t() {}"], ["app/engine/Cargo.lock", "lock2"], ["rust-toolchain.toml", "x"], ["app/right-release.config.mjs", "export default { x: 1 }"]])
    assert.notEqual(keyOf({ ...base, [file]: body }), k, `an edit to ${file} changes the key`);
  assert.notEqual(keyOf(base, { mode: "dev" }), k); assert.notEqual(keyOf(base, { target: "aarch64-apple-darwin" }), k);
  assert.notEqual(keyOf(base, { gateIdentity: "h" }), k); assert.notEqual(keyOf(base, { env: { RUSTFLAGS: "-C x" } }), k);
  assert.equal(keyOf(base, { env: { CARGO_TARGET_DIR: "D:\\t\\run-1", CARGO_HOME: "D:\\h", RUSTC_WRAPPER: "sccache", CARGO: "D:\\shim-1\\cargo.exe" } }), k); assert.notEqual(keyOf(base, { toolchains: [["stable", 1, 2]] }), k);
});
test("nothing is skipped when a staged file is not built by Cargo, its package is not found, or a path dependency is not a committed crate", () => {
  const git = gitOf(base);
  assert.equal(sidecarSourceDirs({ git, commit: C, result: { files: [{ kind: "download", path: "x" }] } }), null);
  assert.equal(sidecarSourceDirs({ git, commit: C, result: { files: [{ kind: "cargo-bin", package: "missing" }] } }), null);
  assert.equal(sidecarSourceDirs({ git: gitOf({ ...base, "app/engine/Cargo.toml": engine.replace("../shared", "../nowhere") }), commit: C, result }), null);
});
test("the commit's own listing and blobs, read by full id, are remembered within a run", () => {
  assert.equal(isRememberedRead("git", ["ls-tree", "-r", "-z", C]), true);
  assert.equal(isRememberedRead("git", ["ls-tree", "-r", "--name-only", "-z", C]), true);
  assert.equal(isRememberedRead("git", ["cat-file", "-p", C]), true);
  assert.equal(isRememberedRead("git", ["ls-tree", "-r", "-z", "HEAD"]), false);
  assert.equal(isRememberedRead("git", ["ls-tree", C, "--", "a"]), false);
});
test("sidecar staging is told its build mode; a caller's RIGHTKIT_BUILD_MODE never reaches it (the key names the mode the gate chose)", async () => {
  const { readFileSync } = await import("node:fs"); const src = readFileSync(new URL("./bin/rightkit-gate.mjs", import.meta.url), "utf8");
  assert.match(src, /RIGHTKIT_BUILD_MODE: "release" \}/);
  assert.doesNotMatch(src, /RIGHTKIT_BUILD_MODE: stage === "dev"/, "the dev stage is retired (NN-5): sidecars stage in release mode only");
  assert.doesNotMatch(src, /\.\.\.\(stage === "dev" \? \{ RIGHTKIT_BUILD_MODE: "dev" \} : \{\}\)/);
});
test("the staged files are compared by path and sha256, not by when the receipt was written", async () => {
  const fs = await import("node:fs"); const os = await import("node:os"); const path = await import("node:path");
  const { stagedFilesDigest } = await import("./bin/rightkit-gate.mjs");
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-receipt-")); const f = path.join(dir, "stage-sidecar.json");
  const files = [{ path: "src-tauri/binaries/e.exe", sha256: "a".repeat(64) }];
  fs.writeFileSync(f, JSON.stringify({ stagedAt: "2026-11-24T10:00:00Z", files })); const one = stagedFilesDigest(f);
  fs.writeFileSync(f, JSON.stringify({ stagedAt: "2026-11-24T11:00:00Z", files })); assert.equal(stagedFilesDigest(f), one, "a new time is the same staging");
  fs.writeFileSync(f, JSON.stringify({ stagedAt: "2026-11-24T11:00:00Z", files: [{ ...files[0], sha256: "b".repeat(64) }] })); assert.notEqual(stagedFilesDigest(f), one, "another binary is not");
  fs.writeFileSync(f, "{"); assert.equal(stagedFilesDigest(f), null);
  fs.rmSync(dir, { recursive: true, force: true });
});
test("a staging the sync removed is put back from its kept copy when the sources match, and kept after each staging", async () => {
  const src = (await import("node:fs")).readFileSync(new URL("./bin/rightkit-gate.mjs", import.meta.url), "utf8");
  assert.match(src, /keyOf\(nowParts\) === prior\.key && Array\.isArray\(prior\.kept\) && typeof prior\.receipt === "string" && !fs\.existsSync\(path\.join\(ds\.path, prior\.receipt\)\)/);
  assert.match(src, /const files = \[\.\.\.new Set\(\[receiptAbs, \.\.\.\[\.\.\.reportedPaths\(result\)\]\.map\(underApp\)\]\)\]/); assert.match(src, /\.\.\.\(kept \? \{ kept \} : \{\}\)/);
});

test("the kept copy of a staging holds every path the step reported, the notices of a staged library included", async () => {
  const { reportedPaths } = await import("./stage-ledger.mjs");
  const staged = { files: [
    { kind: "cargo-bin", path: "src-tauri/binaries/engine.exe", package: "engine" },
    { kind: "native-library", path: "src-tauri/resources/runtime/onnxruntime.dll", license: { path: "src-tauri/resources/third-party/onnxruntime/LICENSE" }, notices: [{ path: "src-tauri/resources/third-party/onnxruntime/NOTICES.txt" }] },
  ] };
  assert.deepEqual([...reportedPaths(staged)].sort(), ["src-tauri/binaries/engine.exe", "src-tauri/resources/runtime/onnxruntime.dll", "src-tauri/resources/third-party/onnxruntime/LICENSE", "src-tauri/resources/third-party/onnxruntime/NOTICES.txt"]);
});

test("a staging of pinned libraries beside Cargo binaries is recorded for the commit's tree; one that runs a command or follows a remote is not", () => {
  const mixed = { files: [{ kind: "cargo-bin", package: "engine" }, { kind: "ffmpeg" }, { kind: "native-library" }, { kind: "resource" }] };
  assert.equal(sidecarSourceDirs({ git: gitOf(base), commit: C, result: mixed }), null, "no list of source folders exists for it");
  assert.equal(treeScopedStaging(mixed), true);
  assert.equal(treeScopedStaging({ files: [{ kind: "cargo-bin", package: "engine" }, { kind: "command" }] }), false);
  assert.equal(treeScopedStaging({ files: [{ kind: "remote" }] }), false);
  assert.equal(treeScopedStaging({ files: [{ kind: "cargo-bin", package: "engine" }, { kind: "remote", archiveSha256: "a".repeat(64) }] }), true, "a remote pinned by its archive digest is fixed by the tree");
  assert.equal(treeScopedStaging({ files: [{ kind: "remote", archiveSha256: "a".repeat(64), latest: { checkedAt: "x" } }] }), false, "a remote that follows a latest release is not");
  assert.equal(treeScopedStaging({ files: [{ kind: "something-new" }] }), false, "a kind this gate does not know is not assumed to be pinned");
  assert.equal(treeScopedStaging({ files: [] }), false); assert.equal(treeScopedStaging(null), false);
  const src = fs.readFileSync(new URL("./bin/rightkit-gate.mjs", import.meta.url), "utf8");
  assert.match(src, /prior\.scope === "tree" \? treeParts\(\) : partsNow\(prior\.dirs\)/);
  assert.match(src, /\.\.\.\(byTree \? \{ scope: "tree" \} : \{\}\)/);
});

test("the web-build cache names what the web build produced; a cache written before holds every declared input", () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-webcache-"));
  const declared = ["app/dist", "app/src-tauri/binaries", "app/src-tauri/resources/runtime"];
  assert.equal(webBuildCacheList(dir, declared), null, "no .complete: not a finished cache");
  fs.writeFileSync(path.join(dir, ".complete"), "2026-11-03T10:00:00.000Z\n");
  assert.deepEqual(webBuildCacheList(dir, declared), declared, "an older cache: every declared input, as it was written");
  fs.writeFileSync(path.join(dir, ".complete"), JSON.stringify({ schema: 2, at: "2026-11-30T00:00:00Z", outputs: ["app/dist"] }));
  assert.deepEqual(webBuildCacheList(dir, declared), ["app/dist"], "HeardRight: the bundle alone, though the app declares its sidecars and runtime too");
  assert.equal(webBuildCacheList(dir, ["app/other"]), null, "an output the commit no longer declares is not restored");
  fs.rmSync(dir, { recursive: true, force: true });
});

test("a scoped snapshot walk reads only the watcher's changed paths, applies the same rules to them, and reports no empty ancestor", async (t) => {
  const { walkSnapshot, inWalkScope } = await import("./stage-ledger.mjs");
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-scoped-walk-"));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  for (const [rel, text] of [["src/a.rs", "a"], ["dist/old.bin", "old"], ["dist/new/out.bin", "new"], ["other/keep.bin", "keep"]]) {
    fs.mkdirSync(path.dirname(path.join(dir, rel)), { recursive: true }); fs.writeFileSync(path.join(dir, rel), text);
  }
  // The commit's ignore rules cover every file here and no directory named "empty".
  const ignoreAll = (cmd, args, opts) => (args.includes("check-ignore") ? { status: 0, stdout: String(opts.input).split("\0").filter((p) => p && !p.endsWith("empty")).map((p) => `${p}\0`).join("") } : { status: 0, stdout: "" });
  const tracked = new Set(["src/a.rs"]);
  const full = walkSnapshot({ dir, tracked, run: ignoreAll, platform: "linux" });
  assert.deepEqual(full.entries.map((e) => e.path), ["dist/new/out.bin", "dist/old.bin", "other/keep.bin"]);
  const scope = { exact: ["dist/old.bin"], roots: ["dist/new"] };
  const scoped = walkSnapshot({ dir, tracked, run: ignoreAll, platform: "linux", scope });
  assert.deepEqual(scoped.entries.map((e) => e.path), ["dist/new/out.bin", "dist/old.bin"], "other/keep.bin is outside the scope and is not read");
  assert.deepEqual(scoped.problems, [], "dist is walked only to reach the scope; it is not an empty directory");
  fs.mkdirSync(path.join(dir, "dist", "new", "empty"));
  assert.match(walkSnapshot({ dir, tracked, run: ignoreAll, platform: "linux", scope }).problems.join("\n"), /dist\/new\/empty is an empty directory/, "an empty directory inside the scope is still refused");
  assert.equal(inWalkScope(scope, "dist/new/out.bin", "linux"), true);
  assert.equal(inWalkScope(scope, "DIST/OLD.BIN", "win32"), true, "folded on Windows as the walk folds");
  assert.equal(inWalkScope(scope, "dist/newer.bin", "linux"), false, "a root is a folder, not a prefix of a name");
});

test("the stage close walks only what the watcher proves changed, and says why when it walks everything", async () => {
  const { snapshotChangeScope } = await import("./bin/rightkit-gate.mjs");
  const ds = { path: "/snap/abc", tree: "t".repeat(40), fullyProven: true };
  const ask = (reply) => ({ residentAsk: () => reply, env: {} });
  assert.deepEqual(await snapshotChangeScope(ask({ ok: true, generation: 7, base: { tree: ds.tree, changed: ["a"], renamed: ["b"] } }), ds), { scope: { exact: ["a"], roots: ["b"] }, generation: 7 });
  assert.match((await snapshotChangeScope(ask({ ok: true, generation: 7 }), ds)).reason, /no change list/);
  assert.match((await snapshotChangeScope(ask({ ok: false, why: "watcher not current" }), ds)).reason, /watcher not current/);
  assert.match((await snapshotChangeScope(ask({ ok: true, generation: 7, base: { tree: "x".repeat(40), changed: [], renamed: [] } }), ds)).reason, /based on tree/);
  assert.match((await snapshotChangeScope(ask({ ok: true, generation: 7, base: { tree: ds.tree, changed: [], renamed: [] } }), { ...ds, fullyProven: false })).reason, /no full walk/);
  assert.match((await snapshotChangeScope({ walkSnapshot: () => ({}), residentAsk: () => ({}) }, ds)).reason, /test walk/);
});
