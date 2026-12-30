import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { builtSources, changedSince, cratesOf, featureList, finished, freshen, loop, prune, run, selection, testPrograms, testTempPrefix, told, usedUnits, writeList } from "./crate-loop.mjs";

const root = path.resolve("/w");

test("a daemon socket fits inside a test directory on a macOS runner", () => {
  const base = "/private/var/folders/td/609dj45d7gl546wl1mn7dsbh0000gn/T";
  const directory = testTempPrefix(base) + "a1Bc23"; // mkdtemp appends six characters.
  assert.equal(path.dirname(directory), path.normalize(base));
  const socket = path.join(directory, "rk-01234567-0123456789abcdef.sock");
  assert.ok(Buffer.byteLength(socket) <= 103, socket);
});
const pkg = (name, ...deps) => ({ name, id: `id-${name}`, manifest_path: path.join(root, "crates", name, "Cargo.toml"), dependencies: deps.map((d) => ({ name: d })) });
const packages = [pkg("a"), pkg("b", "a"), pkg("c", "b"), pkg("d")];
const artifact = (name, extra = {}) => JSON.stringify({ reason: "compiler-artifact", package_id: `id-${name}`, target: { name, kind: ["lib"] }, profile: { test: false }, ...extra });

test("a file that changed, came or went makes its folders new too, and nothing else", () => {
  const { files, folders } = changedSince({ "x/a.rs": "1", "x/b.rs": "1", "y/gone.rs": "1", "z/same.rs": "1" }, { "x/a.rs": "2", "x/b.rs": "1", "x/new.rs": "1", "z/same.rs": "1" });
  assert.deepEqual([...files].sort(), ["x/a.rs", "x/new.rs"]);
  assert.deepEqual([...folders].sort(), [".", "x", "y"]);
});

test("a package that failed, in either call, takes everything that rests on it with it", () => {
  const all = ["a", "b", "c", "d"].map((n) => artifact(n)).join("\n");
  assert.deepEqual([...finished(all, "", packages)], ["a", "b", "c", "d"]);
  assert.deepEqual([...finished(all, "error: could not compile `b` (lib) due to 1 previous error", packages)], ["a", "d"]);
  assert.deepEqual([...finished(`${artifact("d")}\nerror: could not compile \`a\` (lib)`, "", packages)], ["d"], "what was never built is not finished");
});

test("a broken file is never kept as built, however often it is run", () => {
  const good = { "crates/a/src/lib.rs": "good", "crates/d/src/lib.rs": "1", "README.md": "1" };
  const broken = { ...good, "crates/a/src/lib.rs": "broken" };
  let kept = builtSources({}, good, new Set(["a", "b", "c", "d"]), packages, root);
  assert.deepEqual(kept, good);
  for (let n = 0; n < 3; n++) {
    kept = builtSources(kept, broken, new Set(["d"]), packages, root);
    assert.ok(changedSince(kept, broken).files.has("crates/a/src/lib.rs"), `run ${n}: Cargo would take the last good build for the broken file`);
  }
  assert.ok(changedSince(kept, good).files.has("crates/a/src/lib.rs"), "nor is the way back taken for built");
});

test("a run that did not build a package keeps nothing new about it", () => {
  const kept = builtSources({ "crates/a/src/lib.rs": "1" }, { "crates/a/src/lib.rs": "2", "notes.md": "2" }, new Set(["d"]), packages, root);
  assert.deepEqual(kept, {});
});

test("only what differs from the kept build looks new to Cargo", () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "crate-loop-"));
  const git = (...args) => execFileSync("git", args, { cwd: dir });
  git("init", "-q");
  for (const [file, text] of [["one/a.rs", "a"], ["two/b.rs", "b"]]) {
    fs.mkdirSync(path.join(dir, path.dirname(file)), { recursive: true });
    fs.writeFileSync(path.join(dir, file), text);
  }
  git("add", "-A");
  const target = path.join(dir, "target");
  fs.mkdirSync(target);
  assert.equal(freshen(dir, target, "k").kept, false);
  const year = (file) => fs.statSync(path.join(dir, file)).mtime.getUTCFullYear();
  assert.ok(year("one/a.rs") > 2020);
  const hash = (file) => git("hash-object", file).toString().trim();
  const now = { "one/a.rs": hash("one/a.rs"), "two/b.rs": hash("two/b.rs") };
  writeList(target, "k", { ...now, "two/b.rs": "other" }, now);
  assert.equal(freshen(dir, target, "other selection").kept, false);
  assert.ok(year("one/a.rs") > 2020, "what one selection built says nothing for another");
  assert.deepEqual(freshen(dir, target, "k"), { kept: true, changed: 1 });
  assert.equal(year("one/a.rs"), 2020);
  assert.equal(year("one"), 2020);
  assert.ok(year("two/b.rs") > 2020 && year("two") > 2020);
});

test("Gate's features go to their own package in a call that names several", () => {
  const toml = '[workspace.rightkit-a]\nfeatures = "x,y"\n\n[workspace.rightkit-b]\ndir = "."\n\n[workspace.rightkit-c]\nfeatures = "z rightkit-a/w"\n';
  assert.deepEqual(featureList(toml, ["rightkit-a", "rightkit-b", "rightkit-c"]), ["rightkit-a/x", "rightkit-a/y", "rightkit-c/z", "rightkit-a/w"]);
});

test("the test programs come with their package and its folder, each once", () => {
  const line = artifact("a", { profile: { test: true }, executable: "/t/a-1", target: { name: "suite", kind: ["test"] } });
  assert.deepEqual(testPrograms(`${line}\n${line}\nnoise\n${artifact("b")}`, packages), [{ crate: "a", dir: path.join(root, "crates", "a"), name: "suite (test)", exe: "/t/a-1" }]);
});

test("a failed log is told by its errors, or by the tests that failed", () => {
  assert.equal(told("Compiling a\nerror[E0425]: no name\n --> x.rs:1\n\nwarning: other"), "error[E0425]: no name\n --> x.rs:1\n");
  assert.equal(told("running\nfailures:\n    one"), "failures:\n    one");
});

test("clippy's own lines say what a lint-only run finished", () => {
  const packages = [{ id: "a-id", name: "rightkit-a", dependencies: [] }, { id: "b-id", name: "rightkit-b", dependencies: [] }];
  const artifact = (id) => JSON.stringify({ reason: "compiler-artifact", package_id: id });
  const lines = [artifact("a-id"), artifact("b-id"), "error: could not compile `rightkit-b` (lib) due to 1 previous error"].join("\n");
  assert.deepEqual([...finished(lines, lines, packages)], ["rightkit-a"]);
});

test("a part that does not exist is refused before anything runs", async () => {
  await assert.rejects(loop({ crates: [], root: ".", target: "/nonexistent", out: "/nonexistent", part: "both" }), /--part is one of/);
});

test("a stuck program is ended at its limit and its log names the stuck test", async (t) => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "crate-loop-test-"));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const log = path.join(dir, "log");
  const stuck = 'console.log("test hangs has been running for over 60 seconds"); setInterval(() => {}, 1000);';
  const { code, seconds } = await run(process.execPath, ["-e", stuck], { cwd: dir, env: process.env, log, limit: 1500 });
  assert.equal(code, 124);
  assert.ok(seconds < 20);
  assert.match(told(fs.readFileSync(log, "utf8")), /test hangs has been running[\s\S]*not finished after 1\.5 s/);
});

test("the two halves of the tests are every crate once", () => {
  const crates = ["c", "a", "e", "b", "d"];
  assert.deepEqual(cratesOf("tests-1", crates), ["a", "c", "e"]);
  assert.deepEqual(cratesOf("tests-2", crates), ["b", "d"]);
  for (const part of ["all", "tests", "checks", "lint", "docs"]) assert.deepEqual(cratesOf(part, crates), crates);
});

test("a selection is its part, its crates and their features, in any order", () => {
  const key = selection("all", ["a", "b"], ["a/x"]);
  assert.equal(key, selection("all", ["b", "a"], ["a/x"]));
  for (const other of [selection("lint", ["a", "b"], ["a/x"]), selection("all", ["a"], ["a/x"]), selection("all", ["a", "b"], [])]) assert.notEqual(key, other);
});

test("a build from another branch's file takes that file from every other list", (t) => {
  const target = fs.mkdtempSync(path.join(os.tmpdir(), "crate-loop-lists-"));
  t.after(() => fs.rmSync(target, { recursive: true, force: true }));
  const main = { "crates/a/src/lib.rs": "main", "crates/d/src/lib.rs": "1" }, branch = { ...main, "crates/a/src/lib.rs": "branch" };
  writeList(target, "one", main, main);
  writeList(target, "two", branch, branch);
  const lists = JSON.parse(fs.readFileSync(path.join(target, "crate-loop-sources.json"), "utf8"));
  assert.deepEqual(lists, { one: { "crates/d/src/lib.rs": "1" }, two: branch });
  for (let n = 0; n < 20; n++) writeList(target, `k${n}`, branch, branch);
  assert.equal(Object.keys(JSON.parse(fs.readFileSync(path.join(target, "crate-loop-sources.json"), "utf8"))).length, 12);
});

test("what no unit of the run is leaves the kept build, in both of Cargo's layouts", (t) => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "crate-loop-prune-"));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const A = "aaaaaaaaaaaaaaaa", B = "bbbbbbbbbbbbbbbb", C = "cccccccccccccccc", D = "dddddddddddddddd";
  const files = [`deps/liba-${A}.rlib`, `deps/a-${A}.d`, `deps/libb-${B}.rmeta`, `.fingerprint/a-${A}/lib-a`, `.fingerprint/b-${B}/lib-b`, `build/a-${C}/out/x`, `build/b-${B}/out/x`, `build/pkg/${D}/out/x`, `build/pkg/${B}/out/x`, "deps/plain.txt"];
  for (const file of files) { fs.mkdirSync(path.dirname(path.join(dir, file)), { recursive: true }); fs.writeFileSync(path.join(dir, file), ""); }
  const lines = [
    { reason: "compiler-artifact", fresh: true, filenames: [`/t/debug/deps/liba-${A}.rlib`], executable: null },
    { reason: "build-script-executed", out_dir: `C:\\t\\debug\\build\\a-${C}\\out` },
    { reason: "compiler-artifact", filenames: [`/t/debug/build/pkg/${D}/out/pkg.rlib`] },
  ].map((l) => JSON.stringify(l));
  const used = usedUnits(["   Compiling b", ...lines].join("\n"));
  assert.deepEqual([...used].sort(), [A, C, D]);
  prune(dir, used);
  assert.deepEqual(files.filter((f) => fs.existsSync(path.join(dir, f))), files.filter((f) => !f.includes(B)));
});
