// What a call reads, as a digest of the commit's content (call-content.mjs). `node --test packages/release/gate/call-content.test.mjs`. No git, no broker, no cargo:
// a commit is a temp directory (dirSource) or an in-memory file map behind a fake `git cat-file` (gitSource).
import test, { after } from "node:test";
import assert from "node:assert/strict";
import crypto from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { contentIndex, dirSource, gitSource, namedCrates, pathsIn } from "./call-content.mjs";

const BASE = {
  "Cargo.toml": '[workspace]\nmembers = ["crates/*"]\n\n[workspace.dependencies]\nb = { path = "crates/b" }\n',
  "Cargo.lock": "# lock 1\n",
  "rust-toolchain.toml": '[toolchain]\nchannel = "1.99.1"\n',
  "ci/gate.config.json": '{"rust":{}}\n',
  "README.md": "readme 1\n",
  "crates/a/Cargo.toml": '[package]\nname = "a"\n[dependencies]\nb = { path = "../b" }\nserde = "1"\n',
  "crates/a/src/lib.rs": "pub fn a() {}\n",
  "crates/b/Cargo.toml": '[package]\nname = "b"\n[dependencies]\nleaf = { path = "../leaf" }\n',
  "crates/b/src/lib.rs": "pub fn b() {}\n",
  "crates/leaf/Cargo.toml": '[package]\nname = "leaf"\n',
  "crates/leaf/src/lib.rs": "pub fn leaf() {}\n",
  "crates/c/Cargo.toml": '[package]\nname = "c"\n',
  "crates/c/src/lib.rs": "pub fn c() {}\n",
  "crates/d/Cargo.toml": '[package]\nname = "d"\n[dependencies]\nb.workspace = true\n',
  "crates/d/src/lib.rs": "",
  "crates/e/Cargo.toml": '[package]\nname = "e"\n[dependencies]\nfar = { path = "../../../outside" }\n',
  "crates/e/src/lib.rs": "",
  "crates/f/Cargo.toml": '[package]\nname = "f"\n',
  "crates/f/src/lib.rs": "",
  "ci/consumers/x/Cargo.toml": '[package]\nname = "x-consumer"\n[dependencies]\na = { path = "../../../crates/a" }\n',
  "ci/consumers/x/Cargo.lock": "# consumer lock\n",
  "ci/consumers/x/src/main.rs": "fn main() {}\n",
};
const dirs = [];
/** A "commit": BASE with `over` applied (a path to its new text, or null to remove it), written to a temp directory. */
function commit(over = {}) {
  const files = { ...BASE, ...over };
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-content-")); dirs.push(dir);
  for (const [p, text] of Object.entries(files)) { if (text === null) continue; fs.mkdirSync(path.dirname(path.join(dir, p)), { recursive: true }); fs.writeFileSync(path.join(dir, p), text); }
  return { dir, files: Object.fromEntries(Object.entries(files).filter(([, t]) => t !== null)) };
}
after(() => { for (const d of dirs) fs.rmSync(d, { recursive: true, force: true }); });

const call = (...names) => ({ id: `lint:${names.join("+")}`, stage: "lint", crates: names.map((name) => ({ name })), args: ["clippy", ...names.flatMap((n) => ["-p", n]), "--all-targets", "--locked", "--", "-D", "warnings"] });
const consumer = { id: "lint:consumer:ci/consumers/x", stage: "lint", cwd: "ci/consumers/x", consumer: true, crates: [{ name: "a" }], args: ["clippy", "--all-targets", "--locked"] };
const wide = { id: "x", stage: "lint", crates: [], args: ["clippy", "--workspace"] };
const calls = [call("a"), call("a", "c"), call("c"), call("d"), call("e"), call("f"), consumer, wide];
const digestsOf = async (over, extra = {}) => { const idx = await contentIndex({ source: dirSource({ root: commit(over).dir }), calls, ...extra }); return { idx, of: (c) => idx.contentOf(c) }; };

test("two commits whose named crates, path dependencies and top files are byte-identical give the same digest, whatever else differs", async () => {
  const one = await digestsOf({});
  const two = await digestsOf({ "README.md": "readme 2\n", "docs/new.md": "new\n", "crates/c/src/lib.rs": "pub fn c2() {}\n", "crates/d/src/lib.rs": "// changed\n" });
  assert.equal(two.of(call("a")), one.of(call("a")));
  assert.equal(two.of(consumer), one.of(consumer), "a consumer reads its own directory and the crates it depends on");
  // ...and a call that does name the changed crate sees it.
  assert.notEqual(two.of(call("c")), one.of(call("c")));
  assert.notEqual(two.of(call("a", "c")), one.of(call("a", "c")));
  assert.match(one.of(call("a")), /^[0-9a-f]{64}$/);
});

test("a change to a named crate's file, a path dependency's file (transitively), Cargo.lock, the root manifest, the toolchain or the gate config changes the digest", async () => {
  const base = (await digestsOf({})).of(call("a"));
  const changes = {
    "the crate's own file": { "crates/a/src/lib.rs": "pub fn a2() {}\n" },
    "a new file in the crate": { "crates/a/src/extra.rs": "x\n" },
    "its manifest": { "crates/a/Cargo.toml": BASE["crates/a/Cargo.toml"] + "# note\n" },
    "a path dependency": { "crates/b/src/lib.rs": "pub fn b2() {}\n" },
    "a dependency of a dependency": { "crates/leaf/src/lib.rs": "pub fn leaf2() {}\n" },
    "Cargo.lock": { "Cargo.lock": "# lock 2\n" },
    "the root Cargo.toml": { "Cargo.toml": BASE["Cargo.toml"] + "# note\n" },
    "the toolchain file": { "rust-toolchain.toml": '[toolchain]\nchannel = "1.99.2"\n' },
    "the gate config": { "ci/gate.config.json": '{"rust":{"a":{}}}\n' },
    "a cargo config": { ".cargo/config.toml": "[build]\n" },
    "a clippy.toml at the root": { "clippy.toml": "msrv = \"1.70\"\n" },
  };
  for (const [what, over] of Object.entries(changes)) assert.notEqual((await digestsOf(over)).of(call("a")), base, what);
  // A crate that is not in a's closure moves nothing for a; a dependency's change moves only the calls that reach it.
  const withC = await digestsOf({ "crates/c/src/lib.rs": "pub fn c2() {}\n" }); assert.equal(withC.of(call("a")), base);
  const withB = await digestsOf({ "crates/b/src/lib.rs": "pub fn b2() {}\n" }); assert.equal(withB.of(call("c")), (await digestsOf({})).of(call("c")));
});

test("a member that inherits a path dependency with workspace = true reaches it; a dependency the metadata names and the manifest does not is reached too", async () => {
  const base = await digestsOf({}); const withB = await digestsOf({ "crates/b/src/lib.rs": "pub fn b2() {}\n" });
  assert.notEqual(withB.of(call("d")), base.of(call("d")), "d inherits b from [workspace.dependencies]");
  assert.equal(withB.of(call("f")), base.of(call("f")), "f names nothing");
  const metadata = (root) => ({ workspace_root: root, packages: [{ name: "f", manifest_path: `${root}/crates/f/Cargo.toml`, dependencies: [{ name: "b", path: `${root}/crates/b` }] }] });
  const rootOf = commit({}).dir.replace(/\\/g, "/");
  const m1 = await digestsOf({}, { metadata: metadata(rootOf) }); const m2 = await digestsOf({ "crates/b/src/lib.rs": "pub fn b2() {}\n" }, { metadata: metadata(rootOf) });
  assert.notEqual(m2.of(call("f")), m1.of(call("f")), "f depends on b by the metadata's word");
});

test("what cannot be bounded is keyed on the whole snapshot: no crate named, selection by flag, a path out of the workspace, an unknown crate", async () => {
  const base = await digestsOf({});
  const touched = await digestsOf({ "README.md": "readme 2\n" });
  for (const which of [wide, call("e")]) { assert.notEqual(touched.of(which), base.of(which)); assert.equal(base.idx.inputsOf(which).kind, "workspace"); assert.ok(base.idx.inputsOf(which).why); }
  assert.notEqual(touched.of(call("e")), base.of(call("e")));
  assert.equal(touched.of(call("a")), base.of(call("a")), "the whole-snapshot read applies only to the calls that need it");
  assert.equal(base.idx.inputsOf({ args: ["clippy", "-p", "unplanned"] }).kind, "workspace");
  assert.equal(base.idx.inputsOf(call("a")).kind, "closure");
});

test("a consumer manifest is keyed on its own directory and the crates it depends on, with its own lock; the root lock is not its input", async () => {
  const base = await digestsOf({});
  for (const over of [{ "ci/consumers/x/src/main.rs": "fn main() { 1; }\n" }, { "ci/consumers/x/Cargo.lock": "# other\n" }, { "crates/a/src/lib.rs": "x\n" }, { "crates/leaf/src/lib.rs": "x\n" }, { "Cargo.toml": BASE["Cargo.toml"] + "#\n" }]) {
    assert.notEqual((await digestsOf(over)).of(consumer), base.of(consumer), Object.keys(over)[0]);
  }
  assert.equal((await digestsOf({ "Cargo.lock": "# lock 3\n" })).of(consumer), base.of(consumer));
  assert.equal((await digestsOf({ "crates/c/src/lib.rs": "x\n" })).of(consumer), base.of(consumer));
});

test("the same inputs through git objects: batch reads, no working tree, and the same rules", async () => {
  const sha1 = (s) => crypto.createHash("sha1").update(s).digest("hex");
  /** A fake `git cat-file` over an in-memory commit: blob id = sha1 of text, tree id = sha1 of its sorted entries. */
  const repo = (files) => {
    const idOf = (p) => {
      if (p in files) return sha1(`blob ${files[p]}`);
      const prefix = p === "." ? "" : `${p}/`; const kids = new Set();
      for (const f of Object.keys(files)) if (f.startsWith(prefix)) kids.add(f.slice(prefix.length).split("/")[0]);
      return kids.size ? sha1(`tree ${[...kids].sort().map((k) => `${k}=${idOf(prefix + k)}`).join(",")}`) : null;
    };
    const runs = [];
    const run = async (gitDir, args, input) => {
      runs.push(args.join(" "));
      const specs = String(input).split("\n").filter(Boolean).map((s) => (s.endsWith("^{tree}") ? "." : s.slice(s.indexOf(":") + 1)));
      if (args[1] === "--batch-check") return Buffer.from(specs.map((p, i) => { const id = idOf(p); return id ? `${id} ${p in files ? "blob" : "tree"} 1\n` : `${String(input).split("\n")[i]} missing\n`; }).join(""));
      return Buffer.concat(specs.map((p, i) => { const id = idOf(p); if (!id || !(p in files)) return Buffer.from(id ? `${id} tree 0\n\n` : `${String(input).split("\n")[i]} missing\n`); const body = Buffer.from(files[p]); return Buffer.concat([Buffer.from(`${id} blob ${body.length}\n`), body, Buffer.from("\n")]); }));
    };
    return { run, runs };
  };
  const SHA = "1".repeat(40);
  const make = async (over) => { const files = { ...BASE, ...over }; for (const k of Object.keys(files)) if (files[k] === null) delete files[k]; const r = repo(files); const idx = await contentIndex({ source: gitSource({ gitDir: "/repo/.git", commit: SHA, run: r.run }), calls }); return { idx, r }; };
  const one = await make({}); const two = await make({ "README.md": "other\n", "crates/c/src/lib.rs": "pub fn c2() {}\n" });
  assert.equal(two.idx.contentOf(call("a")), one.idx.contentOf(call("a")), "another commit, the same inputs: the same digest");
  assert.notEqual(two.idx.contentOf(call("c")), one.idx.contentOf(call("c")));
  for (const over of [{ "crates/b/src/lib.rs": "x\n" }, { "Cargo.lock": "# 2\n" }, { "ci/gate.config.json": "{}\n" }]) assert.notEqual((await make(over)).idx.contentOf(call("a")), one.idx.contentOf(call("a")), Object.keys(over)[0]);
  // A handful of git processes for the whole run, never one per file, and none of them a worktree read.
  assert.ok(one.r.runs.length <= 20, `${one.r.runs.length} git runs: ${one.r.runs.join(" | ")}`);
  assert.ok(one.r.runs.every((a) => /^cat-file --batch(-check)?$/.test(a)));
  // A missing path is null, a tree is not text.
  const src = gitSource({ gitDir: "/g", commit: SHA, run: repo({ "d/f.txt": "hi" }).run });
  assert.equal((await src.oids(["nope"])).get("nope"), null); assert.equal((await src.texts(["d/f.txt", "d", "nope"])).get("d/f.txt"), "hi");
  const t = await src.texts(["d", "nope"]); assert.equal(t.get("d"), null); assert.equal(t.get("nope"), null);
  assert.throws(() => gitSource({ gitDir: "/g", commit: "main" }), /full object id/);
  await assert.rejects(src.oids(["a\nb"]), /line break/);
});

test("reading helpers: the calls' crates, every path of a manifest", () => {
  assert.deepEqual(namedCrates(["clippy", "-p", "a", "-p", "b", "--all-targets", "--", "-p", "ignored"]), { names: ["a", "b"], wide: false });
  assert.equal(namedCrates(["test", "--workspace"]).wide, true); assert.equal(namedCrates(["doc", "--package=x"]).wide, true); assert.equal(namedCrates(["build", "--manifest-path", "x/Cargo.toml"]).wide, true);
  assert.deepEqual(pathsIn('a = { path = "../a", version = "1" }\n[lib]\npath = \'src/x.rs\'\n'), ["../a", "src/x.rs"]);
});
