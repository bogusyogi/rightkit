import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { spawnSync } from "./background-process.mjs";
import { writeBuildStamp } from "./build-stamp.mjs";
import { SOURCE_IDENTITY_FILE } from "./snapshot-identity.mjs";

function app(t, version = "1.2.3") {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "rk-stamp-"));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  fs.writeFileSync(path.join(root, "package.json"), JSON.stringify({ version }));
  fs.mkdirSync(path.join(root, "part"));
  fs.writeFileSync(path.join(root, "part", "file"), "one\n");
  return root;
}

const sha256 = (text) => createHash("sha256").update(text).digest("hex");
const read = (root) => JSON.parse(fs.readFileSync(path.join(root, "dist", "build-stamp.json"), "utf8"));

test("the stamp names the version, the commit and the component's tree", (t) => {
  const root = app(t);
  const git = (...args) => {
    const result = spawnSync("git", ["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false", ...args], { cwd: root, encoding: "utf8" });
    assert.equal(result.status, 0, result.stderr);
    return result.stdout.trim();
  };
  git("init", "-q");
  git("add", "-A");
  git("commit", "-q", "-m", "one");
  writeBuildStamp({ root, component: "part" });
  assert.deepEqual(read(root), { version: "1.2.3", commit: git("rev-parse", "HEAD"), tree_sha256: sha256(git("rev-parse", "HEAD:part")) });
});

test("a snapshot without git is stamped from its source identity", (t) => {
  const root = app(t);
  const commit = "a".repeat(40);
  const tree = "b".repeat(40);
  fs.writeFileSync(path.join(root, SOURCE_IDENTITY_FILE), JSON.stringify({ commit, trees: { part: tree } }));
  writeBuildStamp({ root, component: "part" });
  assert.deepEqual(read(root), { version: "1.2.3", commit, tree_sha256: sha256(tree) });
});

test("the source identity file is preferred over git", (t) => {
  const root = app(t);
  const commit = "a".repeat(40);
  const tree = "b".repeat(40);
  fs.writeFileSync(path.join(root, SOURCE_IDENTITY_FILE), JSON.stringify({ commit, trees: { part: tree } }));
  const run = () => ({ status: 0, stdout: `${"c".repeat(40)}\n` });
  writeBuildStamp({ root, component: "part", run });
  assert.deepEqual(read(root), { version: "1.2.3", commit, tree_sha256: sha256(tree) });
});

test("the stamp is written byte for byte", (t) => {
  const root = app(t);
  const commit = "a".repeat(40);
  const tree = "b".repeat(40);
  fs.writeFileSync(path.join(root, SOURCE_IDENTITY_FILE), JSON.stringify({ commit, trees: { part: tree } }));
  writeBuildStamp({ root, component: "part" });
  assert.equal(
    fs.readFileSync(path.join(root, "dist", "build-stamp.json"), "utf8"),
    `{\n  "version": "1.2.3",\n  "commit": "${commit}",\n  "tree_sha256": "${sha256(tree)}"\n}\n`,
  );
});

test("no stamp is written without a full commit ID", (t) => {
  const root = app(t);
  for (const commit of ["a".repeat(39), "A".repeat(40), undefined]) {
    fs.writeFileSync(path.join(root, SOURCE_IDENTITY_FILE), JSON.stringify({ commit, trees: { part: "b".repeat(40) } }));
    assert.throws(() => writeBuildStamp({ root, component: "part" }), /source commit is not 40 lowercase hex/);
  }
  assert.equal(fs.existsSync(path.join(root, "dist")), false);
});

test("no stamp is written without a release version or the component's tree", (t) => {
  const root = app(t, "1.2");
  fs.writeFileSync(path.join(root, SOURCE_IDENTITY_FILE), JSON.stringify({ commit: "a".repeat(40), trees: {} }));
  assert.throws(() => writeBuildStamp({ root, component: "part" }), /not x\.y\.z/);
  fs.writeFileSync(path.join(root, "package.json"), JSON.stringify({ version: "1.2.3" }));
  assert.throws(() => writeBuildStamp({ root, component: "part" }), /tree id of part/);
  assert.equal(fs.existsSync(path.join(root, "dist")), false);
});
