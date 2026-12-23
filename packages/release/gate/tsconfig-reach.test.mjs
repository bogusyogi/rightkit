// The reach of a tsconfig chain and the files a type check opens beyond what it names (tsconfig-reach.mjs).
import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { outsideReads, parseJsonc, tsconfigReach } from "./tsconfig-reach.mjs";

const temp = (t, prefix = "rk-reads-") => { const dir = fs.mkdtempSync(path.join(fs.realpathSync(os.tmpdir()), prefix)); t.after(() => fs.rmSync(dir, { recursive: true, force: true })); return dir; };
const writer = (dir) => (f, text) => { fs.mkdirSync(path.dirname(path.join(dir, f)), { recursive: true }); fs.writeFileSync(path.join(dir, f), typeof text === "string" ? text : `${JSON.stringify(text, null, 2)}\n`); };

test("parseJsonc reads comments and trailing commas, and leaves what is inside a string alone", () => {
  assert.deepEqual(parseJsonc('\uFEFF{\n  // one\n  "a": "x // not a comment, } ] /* nor this */", /* two */\n  "b": [1, 2, ],\n  "c": { "d": "e\\"f", },\n}\n'),
    { a: "x // not a comment, } ] /* nor this */", b: [1, 2], c: { d: 'e"f' } });
  assert.deepEqual(parseJsonc('{"a":[1 , // tail\n ], "b": 2}'), { a: [1], b: 2 });
  assert.throws(() => parseJsonc("{ a: 1 }"));
  assert.throws(() => parseJsonc('{ "a": 1,, }'));
});

test("tsconfigReach: the chain of extended files and the fixed start of every pattern, from the repository's root", (t) => {
  const dir = temp(t);
  const write = writer(dir);
  write("packages/a/tsconfig.json", '{\n  // comments are allowed\n  "extends": ["./base.json", "@tsconfig/node22/tsconfig.json"],\n  "include": ["src/**/*", "../b/src/*.d.ts"],\n  "files": ["env.d.ts"],\n  "references": [{ "path": "../c" }],\n}\n');
  write("packages/a/base.json", { extends: "../../tsconfig.base", compilerOptions: { baseUrl: ".", paths: { "@x/*": ["../d/src/*"] }, typeRoots: ["../../node_modules/@types"], rootDirs: ["gen"] } });
  write("tsconfig.base.json", { compilerOptions: { strict: true } });
  assert.deepEqual(tsconfigReach(dir, "packages/a"), {
    ok: true,
    configs: ["packages/a/base.json", "packages/a/tsconfig.json", "tsconfig.base.json"],
    paths: ["node_modules/@types", "packages/a", "packages/a/env.d.ts", "packages/a/gen", "packages/a/src", "packages/b/src", "packages/c", "packages/d/src"],
  });
  // No include: the compiler takes the package's own folder, which the check reads anyway.
  write("packages/e/tsconfig.json", { compilerOptions: {} });
  assert.deepEqual(tsconfigReach(dir, "packages/e"), { ok: true, configs: ["packages/e/tsconfig.json"], paths: [] });
});

test("tsconfigReach: what cannot be placed is not guessed", (t) => {
  const dir = temp(t);
  const write = writer(dir);
  const reach = (name, config) => { write(`packages/${name}/tsconfig.json`, config); return tsconfigReach(dir, `packages/${name}`); };
  assert.equal(reach("bad", "{ not json").ok, false);
  assert.equal(reach("list", "[]").ok, false);
  assert.equal(reach("missing", { extends: "./nowhere.json" }).ok, false);
  assert.equal(reach("above", { include: ["../../../elsewhere/**"] }).ok, false);
  assert.equal(reach("absolute", { files: ["/etc/x.d.ts"] }).ok, false);
  assert.equal(reach("template", { include: ["${configDir}/src"] }).ok, false);
  assert.equal(reach("extends-above", { extends: "../../../tsconfig.json" }).ok, false);
  assert.equal(tsconfigReach(dir, "packages/none").ok, false, "no tsconfig.json");
  assert.match(reach("missing", { extends: "./nowhere.json" }).why, /nowhere\.json/);
  // A folder above the repository is not read at all, whatever is there.
  assert.deepEqual(tsconfigReach(dir, "..", { read: () => "{}" }), { ok: false, why: "../tsconfig.json is outside the repository" });
  assert.deepEqual(tsconfigReach(dir, "/etc", { read: () => "{}" }), { ok: false, why: "/etc/tsconfig.json is outside the repository" });
});

test("tsconfigReach: two files that extend each other are each read once", (t) => {
  const dir = temp(t);
  const write = writer(dir);
  write("packages/ring/tsconfig.json", { extends: "./other.json", include: ["src"] });
  write("packages/ring/other.json", { extends: "./tsconfig.json", include: ["types"] });
  assert.deepEqual(tsconfigReach(dir, "packages/ring"), { ok: true, configs: ["packages/ring/other.json", "packages/ring/tsconfig.json"], paths: ["packages/ring/src", "packages/ring/types"] });
});

test("outsideReads: a file is judged by the folder it really is in; installed files and the machine's own are not the commit's", (t) => {
  const dir = temp(t);
  const write = writer(dir);
  write("packages/a/src/index.ts", "");
  write("packages/b/src/index.ts", "");
  write("packages/z/src/index.ts", "");
  write("node_modules/typescript/lib/lib.d.ts", "");
  fs.mkdirSync(path.join(dir, "packages/a/node_modules/@m"), { recursive: true });
  fs.symlinkSync(path.join(dir, "packages/z"), path.join(dir, "packages/a/node_modules/@m/z"), "dir");
  const reads = ["packages/a", "packages/b", "pnpm-lock.yaml"];
  const at = (f) => path.join(dir, f);
  assert.deepEqual(outsideReads([at("packages/a/src/index.ts"), at("packages/b/src/index.ts"), at("node_modules/typescript/lib/lib.d.ts"), "/usr/lib/node/lib.d.ts", "", "packages/a/src/index.ts"], reads, dir), []);
  // Through the link in node_modules the file is packages/z's, which the check does not say it reads.
  assert.deepEqual(outsideReads([at("packages/a/node_modules/@m/z/src/index.ts"), at("packages/a/src/index.ts")], reads, dir), ["packages/z/src/index.ts"]);
  // A file that really is in a node_modules folder is installed, under whichever package the folder is.
  write("packages/q/node_modules/dep/index.d.ts", "");
  assert.deepEqual(outsideReads([at("packages/q/node_modules/dep/index.d.ts"), at("packages/q/index.ts")], reads, dir), ["packages/q/index.ts"]);
  assert.deepEqual(outsideReads([at("packages/bb/x.ts"), at("README.md"), at("packages/a.ts")], reads, dir), ["README.md", "packages/a.ts", "packages/bb/x.ts"]);
  assert.deepEqual(outsideReads([at("packages/z/src/index.ts")], ["."], dir), []);
});

test("a missing file under an alias of the repository still counts as a read", (t) => {
  const dir = temp(t);
  const root = path.join(dir, "actual");
  const alias = path.join(dir, "alias");
  fs.mkdirSync(root);
  fs.symlinkSync(root, alias, "junction");
  assert.deepEqual(outsideReads([path.join(alias, "missing", "index.ts")], ["src"], alias), ["missing/index.ts"]);
});
