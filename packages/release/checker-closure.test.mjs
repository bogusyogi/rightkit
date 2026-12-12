import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";
import { fileURLToPath, pathToFileURL } from "node:url";
import { CHECKER_CLOSURE_FILES, CHECKER_IDENTITY, explainKeyChange, fileScanCache, runScans } from "./deterministic-scans.mjs";
import { codeClosure } from "./code-closure.mjs";
import { crateFeatureContextDigest } from "./cargo-selection.mjs";
import { createNodeCheckCacheDigest } from "./node-check-cache.mjs";

const HERE = path.dirname(fileURLToPath(import.meta.url));

test("F2: CHECKER_CLOSURE_FILES equals the exact recursive import closure of deterministic-scans.mjs (no package.json)", () => {
  const actual = codeClosure([path.join(HERE, "deterministic-scans.mjs")], HERE)
    .map(({ name }) => `./${name}`)
    .sort();
  assert.deepEqual([...CHECKER_CLOSURE_FILES], actual);
  assert.equal(CHECKER_CLOSURE_FILES.includes("./package.json"), false);
  assert.match(CHECKER_IDENTITY, /^checker#[0-9a-f]{16}$/);
});

test("Internal Class A row keys stay invariant when gate .mjs files move to a new path or change unrelated modules", async (t) => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-internal-invariant-"));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));

  const gateA = path.join(dir, "sealed-gate-a");
  const gateB = path.join(dir, "sealed-gate-b");
  const closure = codeClosure([path.join(HERE, "deterministic-scans.mjs")], HERE);
  for (const gateDir of [gateA, gateB]) {
    for (const { name, text } of closure) {
      const out = path.join(gateDir, name);
      fs.mkdirSync(path.dirname(out), { recursive: true });
      fs.writeFileSync(out, text);
    }
  }
  fs.appendFileSync(path.join(gateB, "lock-graph.mjs"), "\n// unrelated gate edit\n");

  const modA = await import(pathToFileURL(path.join(gateA, "deterministic-scans.mjs")).href);
  const modB = await import(pathToFileURL(path.join(gateB, "deterministic-scans.mjs")).href);
  assert.notEqual(modB.CHECKER_IDENTITY, modA.CHECKER_IDENTITY);
  assert.equal(modA.INTERNAL_RULES_SCHEMA, "rightkit.internal-rules/1");

  const repo = path.join(dir, "repo");
  const cacheDir = path.join(dir, "cache");
  fs.mkdirSync(repo, { recursive: true });
  fs.writeFileSync(path.join(repo, "package.json"), '{"name":"invariant-fixture","license":"MIT"}');

  const digestVal = JSON.stringify({ files: [["package.json", "a".repeat(40)]] }) + ":" + "0".repeat(64);
  const plan = {
    roots: { contentRoot: repo, liveRoot: repo },
    scans: [{ id: "license", class: "A", command: "internal:license", internal: "license", files: ["package.json"] }],
  };

  const cacheA = { ...modA.fileScanCache(cacheDir), digest: () => digestVal };
  const runA = await modA.runScans(plan, { classes: ["A"], cache: cacheA, classACacheForecast: (rows) => rows.map((r) => ({ id: r.id, expected: "run" })) });
  assert.equal(runA.ok, true);
  assert.deepEqual(runA.classACacheDecision.dispatchedRows, ["license"]);

  const keyA = runA.classACacheDecision.fingerprints[0].key;
  assert.equal(runA.classACacheDecision.fingerprints[0].toolVersion, "rightkit.internal-rules/1");

  const cacheB = { ...modB.fileScanCache(cacheDir), digest: () => digestVal };
  const runB = await modB.runScans(plan, {
    classes: ["A"],
    cache: cacheB,
    classACacheForecast: (rows) => {
      assert.equal(rows[0].key, keyA);
      assert.equal(rows[0].toolVersion, "rightkit.internal-rules/1");
      return rows.map((r) => ({ id: r.id, key: keyA, expected: "hit", status: "pass" }));
    },
  });
  assert.equal(runB.ok, true);
  assert.deepEqual(runB.cacheHits, ["license"]);
  assert.deepEqual(runB.classACacheDecision.dispatchedRows, []);
});

test("F1: crateFeatureContextDigest isolates unrelated siblings and path deps", (t) => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-fc-digest-"));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  fs.writeFileSync(path.join(dir, "Cargo.toml"), '[workspace]\nmembers = ["a", "b", "dep"]\n');
  fs.writeFileSync(path.join(dir, "Cargo.lock"), [
    "version = 3",
    '[[package]]\nname = "dep"\nversion = "0.1.0"\n',
    '[[package]]\nname = "a"\nversion = "0.1.0"\ndependencies = ["dep"]\n',
    '[[package]]\nname = "b"\nversion = "0.1.0"\n',
  ].join("\n"));
  for (const [pkg, body] of [
    ["a", '[package]\nname = "a"\nversion = "0.1.0"\n[dependencies]\ndep = { path = "../dep" }\n'],
    ["b", '[package]\nname = "b"\nversion = "0.1.0"\n[features]\nf = []\n'],
    ["dep", '[package]\nname = "dep"\nversion = "0.1.0"\n'],
  ]) {
    fs.mkdirSync(path.join(dir, pkg, "src"), { recursive: true });
    fs.writeFileSync(path.join(dir, pkg, "Cargo.toml"), body);
    fs.writeFileSync(path.join(dir, pkg, "src/lib.rs"), "");
  }
  const memo = new Map();
  const a0 = crateFeatureContextDigest(dir, "a", { memo });
  const b0 = crateFeatureContextDigest(dir, "b", { memo });
  fs.writeFileSync(path.join(dir, "b/Cargo.toml"), '[package]\nname = "b"\nversion = "0.1.0"\n[features]\ndefault = ["f"]\nf = []\n');
  assert.equal(crateFeatureContextDigest(dir, "a"), a0);
  assert.notEqual(crateFeatureContextDigest(dir, "b"), b0);
  fs.writeFileSync(path.join(dir, "dep/Cargo.toml"), '[package]\nname = "dep"\nversion = "0.2.0"\n');
  assert.notEqual(crateFeatureContextDigest(dir, "a"), a0);
  assert.equal(crateFeatureContextDigest(dir, "b"), crateFeatureContextDigest(dir, "b"));
});
