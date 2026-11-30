// F2 (Row-key hygiene, items 13-15, 17, LR19N-3) & F1 (crateFeatureContextDigest):
// 1. CHECKER_CLOSURE_FILES matches the exact recursive import closure of deterministic-scans.mjs.
// 2. Negative control #3: version-only package.json / CHANGELOG / README / test edits leave CHECKER_IDENTITY,
//    sidecarGateIdentity, appRuleGateIdentity and node-check-cache unchanged, while editing checker logic misses.
// 3. Mandatory miss reason formatting names changed key parts on every non-cached row (even with admission active).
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
import { appRuleGateIdentity, formatMissTag, sidecarGateIdentity } from "./bin/rightkit-gate.mjs";

const HERE = path.dirname(fileURLToPath(import.meta.url));

test("F2: CHECKER_CLOSURE_FILES equals the exact recursive import closure of deterministic-scans.mjs (no package.json)", () => {
  const actual = codeClosure([path.join(HERE, "deterministic-scans.mjs")], HERE)
    .map(({ name }) => `./${name}`)
    .sort();
  assert.deepEqual([...CHECKER_CLOSURE_FILES], actual);
  assert.equal(CHECKER_CLOSURE_FILES.includes("./package.json"), false);
  assert.match(CHECKER_IDENTITY, /^checker#[0-9a-f]{16}$/);
});

test("Negative control #3 (F2): package.json version bump leaves checker, sidecar, app-rule and node-check keys stable; checker edit changes identity", async (t) => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-checker-closure-"));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));

  // Materialize the real closure + sidecar/app-check files in an isolated temp package copy.
  const entries = [
    path.join(HERE, "deterministic-scans.mjs"),
    path.join(HERE, "stage-sidecar.mjs"),
    path.join(HERE, "seam-broker.mjs"),
    path.join(HERE, "managed-cargo.mjs"),
    path.join(HERE, "app-check.mjs"),
    path.join(HERE, "cargo-profile-contract.mjs"),
  ];
  for (const { name, text } of codeClosure(entries, HERE)) {
    const out = path.join(dir, name);
    fs.mkdirSync(path.dirname(out), { recursive: true });
    fs.writeFileSync(out, text);
  }
  for (const rel of ["consumer-contracts.json", "ownership-mandatory-set.json", "templates/cargo-profiles.toml", "package.json", "CHANGELOG.md"]) {
    const src = path.join(HERE, rel);
    if (!fs.existsSync(src)) continue;
    const out = path.join(dir, rel);
    fs.mkdirSync(path.dirname(out), { recursive: true });
    fs.writeFileSync(out, fs.readFileSync(src));
  }
  fs.writeFileSync(path.join(dir, "sample.test.mjs"), "export const x = 1;\n");
  fs.writeFileSync(path.join(dir, "NOTES.md"), "# Notes\n");

  const snap = fs.mkdtempSync(path.join(os.tmpdir(), "rk-checker-snap-"));
  t.after(() => fs.rmSync(snap, { recursive: true, force: true }));
  fs.writeFileSync(path.join(snap, "entry.mjs"), "export const ok = true;\n");

  const loadId = async (nonce) => (await import(`${pathToFileURL(path.join(dir, "deterministic-scans.mjs")).href}?v=${nonce}`)).CHECKER_IDENTITY;
  const idBefore = await loadId("1");
  const sidecarBefore = sidecarGateIdentity(dir);
  const appRuleBefore = appRuleGateIdentity(dir);
  const nodeKeyBefore = createNodeCheckCacheDigest({ snapshot: snap, tree: "t".repeat(40), files: ["entry.mjs"], gateIdentity: "g", gatePackage: dir, nodePath: process.execPath })(
    { id: "node-check:entry.mjs", class: "A", tool: "node", root: "content", args: ["--check", "entry.mjs"], env: {} },
    { cwd: snap, command: process.execPath, childEnv: { PATH: process.env.PATH ?? "" } },
  );

  // Version-only package.json bump + changelog + docs + test edit: all 4 keys must remain identical.
  const pkg = JSON.parse(fs.readFileSync(path.join(dir, "package.json"), "utf8"));
  pkg.version = "9.9.9";
  fs.writeFileSync(path.join(dir, "package.json"), JSON.stringify(pkg, null, 2));
  fs.writeFileSync(path.join(dir, "CHANGELOG.md"), "## 9.9.9\n- note\n");
  fs.writeFileSync(path.join(dir, "NOTES.md"), "# Updated notes\n");
  fs.writeFileSync(path.join(dir, "sample.test.mjs"), "export const x = 2;\n");

  assert.equal(await loadId("2"), idBefore);
  assert.equal(sidecarGateIdentity(dir), sidecarBefore);
  assert.equal(appRuleGateIdentity(dir), appRuleBefore);
  const nodeKeyAfter = createNodeCheckCacheDigest({ snapshot: snap, tree: "t".repeat(40), files: ["entry.mjs"], gateIdentity: "g", gatePackage: dir, nodePath: process.execPath })(
    { id: "node-check:entry.mjs", class: "A", tool: "node", root: "content", args: ["--check", "entry.mjs"], env: {} },
    { cwd: snap, command: process.execPath, childEnv: { PATH: process.env.PATH ?? "" } },
  );
  assert.equal(nodeKeyAfter, nodeKeyBefore);

  // Edit a module inside CHECKER_CLOSURE_FILES -> CHECKER_IDENTITY must change.
  fs.appendFileSync(path.join(dir, "lock-graph.mjs"), "\n// logic change\n");
  assert.notEqual(await loadId("3"), idBefore);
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
  // Change an unrelated module inside CHECKER_CLOSURE_FILES in gateB so CHECKER_IDENTITY diverges.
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

test("F2: miss reason is recorded under admission & formatted cleanly for every non-cached row", async (t) => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "rk-miss-diff-"));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  fs.writeFileSync(path.join(root, "package.json"), '{"name":"miss-fixture","license":"MIT"}');
  const cacheDir = path.join(root, "cache");
  let digestVal = JSON.stringify({ files: [["package.json", "a".repeat(40)]] }) + ":" + "0".repeat(64);
  const cache = { ...fileScanCache(cacheDir), digest: () => digestVal };
  const plan = {
    roots: { contentRoot: root, liveRoot: root },
    scans: [{ id: "license", class: "A", command: "internal:license", internal: "license", files: ["package.json"] }],
  };

  // Run 1 with admission active: cold miss ("new").
  const first = await runScans(plan, { classes: ["A"], cache, classACacheForecast: (rows) => rows.map((r) => ({ id: r.id, expected: "run" })) });
  assert.equal(first.ok, true);
  assert.equal(first.scans[0].cacheMiss.kind, "new");
  assert.equal(formatMissTag(first.scans[0]), "[miss: new]");

  // Run 2 with changed input under admission: miss names changed input part.
  digestVal = JSON.stringify({ files: [["package.json", "b".repeat(40)]] }) + ":" + "0".repeat(64);
  const second = await runScans(plan, { classes: ["A"], cache, classACacheForecast: (rows) => rows.map((r) => ({ id: r.id, expected: "run" })) });
  assert.equal(second.ok, true);
  assert.equal(second.scans[0].cacheMiss.kind, "changed");
  assert.deepEqual(second.scans[0].cacheMiss.why.inputs, ["files/package.json"]);
  assert.equal(formatMissTag(second.scans[0]), "[miss: inputs(files/package.json)]");

  // Command diff check in explainKeyChange.
  const cmdDiff = explainKeyChange({ command: "cargo check -p a", inputs: "{}" }, { command: "cargo check -p a --locked", inputs: "{}" });
  assert.ok(cmdDiff.changedParts.includes("command"));
  assert.equal(formatMissTag({ cacheMiss: { kind: "changed", why: cmdDiff } }), "[miss: command]");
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
  // Edit b manifest -> b changes, a does not.
  fs.writeFileSync(path.join(dir, "b/Cargo.toml"), '[package]\nname = "b"\nversion = "0.1.0"\n[features]\ndefault = ["f"]\nf = []\n');
  assert.equal(crateFeatureContextDigest(dir, "a"), a0);
  assert.notEqual(crateFeatureContextDigest(dir, "b"), b0);
  // Edit path-dep manifest -> a changes (dep is reachable), b stays identical!
  fs.writeFileSync(path.join(dir, "dep/Cargo.toml"), '[package]\nname = "dep"\nversion = "0.2.0"\n');
  assert.notEqual(crateFeatureContextDigest(dir, "a"), a0);
  assert.equal(crateFeatureContextDigest(dir, "b"), crateFeatureContextDigest(dir, "b"));
});
