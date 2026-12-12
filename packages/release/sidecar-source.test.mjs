import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";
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

test("the commit's own listing and blobs, read by full id, are remembered within a run", () => {
  assert.equal(isRememberedRead("git", ["ls-tree", "-r", "-z", C]), true);
  assert.equal(isRememberedRead("git", ["ls-tree", "-r", "--name-only", "-z", C]), true);
  assert.equal(isRememberedRead("git", ["cat-file", "-p", C]), true);
  assert.equal(isRememberedRead("git", ["ls-tree", "-r", "-z", "HEAD"]), false);
  assert.equal(isRememberedRead("git", ["ls-tree", C, "--", "a"]), false);
});
test("the kept copy of a staging holds every path the step reported, the notices of a staged library included", async () => {
  const { reportedPaths } = await import("./stage-ledger.mjs");
  const staged = { files: [
    { kind: "cargo-bin", path: "src-tauri/binaries/engine.exe", package: "engine" },
    { kind: "native-library", path: "src-tauri/resources/runtime/onnxruntime.dll", license: { path: "src-tauri/resources/third-party/onnxruntime/LICENSE" }, notices: [{ path: "src-tauri/resources/third-party/onnxruntime/NOTICES.txt" }] },
  ] };
  assert.deepEqual([...reportedPaths(staged)].sort(), ["src-tauri/binaries/engine.exe", "src-tauri/resources/runtime/onnxruntime.dll", "src-tauri/resources/third-party/onnxruntime/LICENSE", "src-tauri/resources/third-party/onnxruntime/NOTICES.txt"]);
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
