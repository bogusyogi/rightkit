// orthic#36 proposal 107 (rightkit#2122): preflight G38 refuses a byte copy under packages/build-control-policy/src that differs from its
// source in packages/release.
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { catalogCurrent, consumerCopies } from "../preflight.mjs";

const REPO = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const FILES = ["packages/release/rightkit-sync.mjs"];

// The two folders the copies live in, taken from this checkout into a scratch root the rule reads.
function tree(t) {
  const dir = fs.mkdtempSync(path.join(fs.realpathSync(os.tmpdir()), "rk-consumer-copies-test-"));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const release = path.join(REPO, "packages", "release");
  fs.mkdirSync(path.join(dir, "packages", "release"), { recursive: true });
  for (const entry of fs.readdirSync(release, { withFileTypes: true })) {
    if (entry.isFile()) fs.copyFileSync(path.join(release, entry.name), path.join(dir, "packages", "release", entry.name));
  }
  fs.cpSync(path.join(REPO, "packages", "build-control-policy", "src"), path.join(dir, "packages", "build-control-policy", "src"), { recursive: true, filter: (src) => !src.split(path.sep).includes("node_modules") });
  fs.mkdirSync(path.join(dir, "crates", "rightkit-ownership", "src"), { recursive: true });
  fs.copyFileSync(path.join(REPO, "crates", "rightkit-ownership", "src", "ownership-repositories.json"), path.join(dir, "crates", "rightkit-ownership", "src", "ownership-repositories.json"));
  fs.mkdirSync(path.join(dir, "crates", "rightkit-ownership", "catalog"), { recursive: true });
  fs.copyFileSync(path.join(release, "rightkit-ownership.json"), path.join(dir, "crates", "rightkit-ownership", "catalog", "ownership-catalog.json"));
  return dir;
}

test("the committed copies equal their sources", (t) => {
  assert.deepEqual(consumerCopies({ root: tree(t), files: FILES }), []);
});

test("a stale ownership catalog copy fails preflight by name", (t) => {
  const root = tree(t);
  const copy = path.join(root, "packages/build-control-policy/src/ownership-session-catalog.json");
  const catalog = JSON.parse(fs.readFileSync(copy, "utf8"));
  catalog.capabilities = catalog.capabilities.slice(1);
  fs.writeFileSync(copy, `${JSON.stringify(catalog, null, 2)}\n`);
  const problems = consumerCopies({ root, files: FILES });
  assert.deepEqual(problems.map((p) => p.subject), ["packages/build-control-policy/src/ownership-session-catalog.json"]);
  assert.match(problems[0].fix, /ownership --write-manifest/);
});

test("a stale copy of a script fails preflight by name", (t) => {
  const root = tree(t);
  const names = ["background-process", "ownership-availability", "ownership-dependency-allowlist", "ownership-source", "rightkit-drift"];
  const copies = names.map((name) => `packages/build-control-policy/src/${name}.mjs`);
  for (const copy of copies) fs.appendFileSync(path.join(root, copy), "// edited here\n");
  assert.deepEqual(consumerCopies({ root, files: FILES }).map((p) => p.subject).sort(), copies);
});
test("a missing repository registry copy fails preflight", (t) => {
  const root = tree(t);
  fs.rmSync(path.join(root, "packages/build-control-policy/src/ownership-repositories.json"));
  assert.deepEqual(consumerCopies({ root, files: FILES }).map((p) => p.subject), ["packages/build-control-policy/src/ownership-repositories.json"]);
});

test("a stale crate registry copy fails preflight by name, and its change triggers the check", (t) => {
  const root = tree(t);
  const copy = path.join(root, "crates/rightkit-ownership/src/ownership-repositories.json");
  fs.writeFileSync(copy, fs.readFileSync(copy, "utf8").replace("bogusyogi/prana", "bogusyogi/pulse"));
  const crateFile = "crates/rightkit-ownership/src/ownership-repositories.json";
  assert.deepEqual(consumerCopies({ root, files: [crateFile] }).map((p) => p.subject), [crateFile]);
  assert.deepEqual(consumerCopies({ root, files: ["scripts/preflight.mjs"] }), []);
});

test("a stale catalog embedded in the crate fails preflight, and a change to its source triggers the check", (t) => {
  const root = tree(t);
  const copy = "crates/rightkit-ownership/catalog/ownership-catalog.json";
  fs.appendFileSync(path.join(root, copy), "\n");
  assert.deepEqual(consumerCopies({ root, files: ["packages/release/rightkit-ownership.json"] }).map((p) => p.subject), [copy]);
});

test("a unit whose declaration is missing from the catalog fails preflight", (t) => {
  const root = tree(t);
  const declared = "packages/new-unit/rightkit-ownership.json";
  assert.deepEqual(catalogCurrent({ root, files: ["scripts/preflight.mjs"] }), []);
  assert.deepEqual(catalogCurrent({ root: REPO, files: [declared] }), []);
  assert.deepEqual(catalogCurrent({ root, files: [declared] }).map((p) => p.subject), ["packages/release/rightkit-ownership.json"]);
});

test("the check never writes the tree it checks", (t) => {
  const root = tree(t);
  const copy = path.join(root, "packages/build-control-policy/src/ownership-fingerprints.json");
  fs.writeFileSync(copy, "{}\n");
  assert.equal(consumerCopies({ root, files: FILES }).length, 1);
  assert.equal(fs.readFileSync(copy, "utf8"), "{}\n");
});

test("a repository without rightkit-sync.mjs runs nothing", () => {
  assert.deepEqual(consumerCopies({ root: "/nonexistent", files: ["scripts/preflight.mjs"] }), []);
});
