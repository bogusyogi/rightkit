import test from "node:test";
import assert from "node:assert/strict";
import { fileURLToPath } from "node:url";
import { crateWorkspaces, pathDependencies, reverseDependents } from "../../packages/release/crate-workspaces.mjs";
import { reviewedScanUpgrade, selectRust, selectNpm } from "./select.mjs";
import { selectionArgs } from "./shards.mjs";

const bridge = "rightkit-chat-bridge";
const members = [bridge, "dependent", "other", "unrelated"].map((name) => ({ name, dir: `crates/${name}` }));
const packages = ["ci", "consumer", "other", "unrelated"].map((name) => ({
  name: `@rightkit/${name}`, dir: `packages/${name}`, deps: name === "consumer" ? ["@rightkit/ci"] : [],
}));
const dependents = (names) => new Set(names.includes(bridge) ? ["dependent"] : []);
const rust = (changedPaths) => selectRust({ changedPaths, members, dependents });
const npm = (changedPaths) => selectNpm({ changedPaths, packages });

for (const file of ["ci-plan", "select", "gate-evidence", "ci-plan-command-coverage.test", "ci-plan-selection.test"]) {
  test(`planner change ${file} has bounded coverage in both registries`, () => {
    const paths = [`scripts/ci/${file}.mjs`];
    assert.deepEqual(rust(paths), { all: false, test: [bridge], check: ["dependent"] });
    assert.deepEqual(npm(paths), { all: false, test: ["packages/ci"] });
  });
}

test("planning changes add coverage without dropping units or overriding global refusals", () => {
  const paths = ["scripts/ci/ci-plan.mjs", "scripts/ci/select.mjs", "crates/other/src/lib.rs", "packages/other/index.js"];
  assert.deepEqual(rust(paths), { all: false, test: ["other", bridge], check: ["dependent"] });
  assert.deepEqual(npm(paths), { all: false, test: ["packages/ci", "packages/other"] });
  assert.deepEqual(npm([...paths, "packages/ci/manifest.mjs"]).test, ["packages/ci", "packages/consumer", "packages/other"]);
  for (const global of ["scripts/ci/gate.mjs", ".github/workflows/ci.yml", "scripts/ci/shards.mjs"]) {
    for (const select of [rust, npm]) assert.throws(() => select([...paths, global]), /global input/);
  }
  assert.throws(() => selectRust({ changedPaths: paths, members: [] }), /requires rightkit-chat-bridge/);
  assert.throws(() => selectNpm({ changedPaths: paths, packages: [] }), /requires @rightkit\/ci/);
});

test("the #2332 planner fix and a simultaneous contract pin still cover the release package", () => {
  const changedPaths = ["scripts/ci/ci-plan.mjs", "scripts/ci/ci-plan-command-coverage.test.mjs", "packages/release/contract-nn.json"];
  assert.deepEqual(rust(changedPaths), { all: false, test: [bridge], check: ["dependent"] });
  const release = { name: "@rightkit/release", dir: "packages/release", deps: [] };
  assert.deepEqual(selectNpm({ changedPaths, packages: [...packages, release] }), { all: false, test: ["packages/ci", "packages/release"] });
});

const closurePair = ["7b153186dcdbbedee5bf1929383283193b1b00ce", "284285cef181cd8bbfa626f23ba3abb394662ab6"];
test("#2350 selects the three real engine dependents and preserves mixed source changes", () => {
  const changedPaths = ["scripts/ci/shards.mjs", "scripts/ci/select.mjs", "packages/other/index.js"];
  const scanUpgrade = reviewedScanUpgrade(changedPaths, () => closurePair);
  const root = fileURLToPath(new URL("../../", import.meta.url));
  const workspaces = crateWorkspaces(root);
  const deps = pathDependencies(root, {}, workspaces);
  const select = (paths) => selectRust({ changedPaths: paths, scanUpgrade, members: workspaces, dependents: (names) => reverseDependents(names, deps) });
  const selection = select(changedPaths);
  assert.deepEqual(selection.test, ["rightkit-agent-engine-core"]);
  assert.deepEqual(selection.check, ["rightkit-agent-engine", "rightkit-agent-engine-mobile-runtime", "rightkit-agent-server"]);
  assert.deepEqual(select([...changedPaths, "crates/rightkit-chat-bridge/src/lib.rs"]).test, ["rightkit-agent-engine-core", bridge]);
  assert.deepEqual(selectNpm({ changedPaths, scanUpgrade, packages }).test, ["packages/ci", "packages/other"]);
  assert.throws(() => selectRust({ changedPaths, scanUpgrade, members }), /requires rightkit-agent-engine-core/);
  for (const extra of ["scripts/ci/gate.mjs", ".github/workflows/ci.yml", "ci/shards.json"]) {
    const mixed = [...changedPaths, extra];
    assert.throws(() => select(mixed), /global input/);
    assert.throws(() => selectNpm({ changedPaths: mixed, scanUpgrade, packages }), /global input/);
  }
});

test("#2366 and #2350 qualify together only for both reviewed transitions", () => {
  const workflow = ".github/workflows/ci.yml";
  const shards = "scripts/ci/shards.mjs";
  const paths = [workflow, shards];
  const limitPair = ["c4cad4990991a115b0c4fd3d31bfbf2946abee13", "648d7c27708ea2f53d5d3c8146138d550920523d"];
  const scanUpgrade = reviewedScanUpgrade(paths, (file) => file === workflow ? limitPair : closurePair);
  const engine = "rightkit-agent-engine-core";
  const rustUnits = [...members, { name: engine, dir: "crates/" + engine }];
  const npmUnits = [...packages, { name: "@rightkit/release", dir: "packages/release", deps: [] }];
  assert.deepEqual(selectRust({ changedPaths: paths, members: rustUnits, dependents, scanUpgrade }).test, [engine]);
  assert.deepEqual(selectNpm({ changedPaths: paths, packages: npmUnits, scanUpgrade }).test,
    ["packages/ci", "packages/consumer", "packages/release"]);
  for (const wrong of paths) {
    assert.equal(reviewedScanUpgrade(paths, (file) => file === wrong ? [null, null] : file === workflow ? limitPair : closurePair), false);
  }
  const changedPaths = [...paths, "scripts/ci/gate.mjs"];
  assert.throws(() => selectRust({ changedPaths, members: rustUnits, dependents, scanUpgrade }), /global input/);
  assert.throws(() => selectNpm({ changedPaths, packages: npmUnits, scanUpgrade }), /global input/);
});

test("#2350 requires the exact old and new shards blobs in both registries", () => {
  const changedPaths = ["scripts/ci/shards.mjs"];
  const [base, head] = closurePair;
  for (const pair of [[head, base], [null, head], [base, null], [base, base], [head, head]]) {
    const scanUpgrade = reviewedScanUpgrade(changedPaths, () => pair);
    assert.equal(scanUpgrade, false);
    assert.throws(() => selectRust({ changedPaths, scanUpgrade, members }), /global input/);
    assert.throws(() => selectNpm({ changedPaths, scanUpgrade, packages }), /global input/);
  }
});

test("a push without a baseline and gate dispatch both select the parent diff", () => {
  const parent = "a".repeat(40);
  assert.deepEqual(selectionArgs({ event: "push", parent }).args, ["--base", parent]);
  assert.deepEqual(selectionArgs({ event: "workflow_dispatch", request: { kind: "gate" }, parent }).args, ["--base", parent]);
});

for (const [change, pair] of [
  ["#2340 rollback", ["59e0a5de4b05937b96d9903db30d2aafdd5cbc97", "fda8520c8664de055902c095b85478be7758ba23"]],
  ["#2366 native cache budget", ["c4cad4990991a115b0c4fd3d31bfbf2946abee13", "648d7c27708ea2f53d5d3c8146138d550920523d"]],
  ["#2351 dispatch-only", ["fda8520c8664de055902c095b85478be7758ba23", "c4cad4990991a115b0c4fd3d31bfbf2946abee13"]],
]) test(`exact ${change} workflow transition preserves native coverage without changing gate.mjs`, () => {
  const file = ".github/workflows/ci.yml";
  const changedPaths = [file, "scripts/ci/select.mjs"];
  const scanUpgrade = reviewedScanUpgrade(changedPaths, () => pair);
  assert.equal(scanUpgrade, true);
  assert.deepEqual(selectRust({ changedPaths, members, dependents, scanUpgrade }).test, [bridge]);
  const release = { name: "@rightkit/release", dir: "packages/release", deps: [] };
  assert.deepEqual(selectNpm({ changedPaths, packages: [...packages, release], scanUpgrade }).test,
    ["packages/ci", "packages/consumer", "packages/release"]);
  for (const ids of [[pair[1], pair[0]], [null, pair[1]], [pair[0], null]]) {
    assert.equal(reviewedScanUpgrade(changedPaths, () => ids), false);
  }
  assert.equal(reviewedScanUpgrade([...changedPaths, "scripts/ci/gate.mjs"], () => pair), false);
  assert.throws(() => selectRust({ changedPaths: [...changedPaths, "scripts/ci/shards.mjs"], members, scanUpgrade }), /global input/);
});

test("only the reviewed Windows scanner upgrade selects release and preserves other coverage", () => {
  const beforeAfter = {
    ".github/workflows/ci.yml": ["fef06e48bf7f89ab9e2a8bb339706718db307bf6", "fda8520c8664de055902c095b85478be7758ba23"],
    "scripts/ci/gate.mjs": ["87529667a21d986af774f56e17d32e477362380a", "891e489583141ac92ca84fa9ae1b746d2466f086"],
  };
  const paths = Object.keys(beforeAfter);
  const scanUpgrade = reviewedScanUpgrade(paths, (file) => beforeAfter[file]);
  assert.equal(scanUpgrade, true);
  const changedPaths = [...paths, "crates/other/src/lib.rs", "packages/other/index.js"];
  assert.deepEqual(selectRust({ changedPaths, scanUpgrade, members, dependents }), { all: false, test: ["other", bridge], check: ["dependent"] });
  const withRelease = [...packages, { name: "@rightkit/release", dir: "packages/release", deps: [] },
    { name: "@rightkit/client", dir: "packages/client", deps: ["@rightkit/release"] }];
  assert.deepEqual(selectNpm({ changedPaths, scanUpgrade, packages: withRelease }).test, ["packages/ci", "packages/client", "packages/consumer", "packages/other", "packages/release"]);
  assert.throws(() => selectNpm({ changedPaths, scanUpgrade, packages }), /requires @rightkit\/release/);
  const mixed = [...changedPaths, "scripts/ci/shards.mjs"];
  assert.throws(() => selectRust({ changedPaths: mixed, scanUpgrade, members }), /global input/);
  assert.throws(() => selectNpm({ changedPaths: mixed, scanUpgrade, packages: withRelease }), /global input/);
  for (const path of paths) {
    assert.equal(reviewedScanUpgrade([path], (f) => beforeAfter[f]), false);
    for (const side of [0, 1]) {
      const changed = (file) => beforeAfter[file].map((id, i) => file === path && side === i ? "a".repeat(40) : id);
      assert.equal(reviewedScanUpgrade(paths, changed), false);
    }
  }
});

test("#2337 limits consolidation approval to the reviewed planner and keeps product selection", () => {
  const changedPaths = ["scripts/ci/shards.mjs", "scripts/ci/select.mjs", "crates/rightkit-chat-bridge/src/lib.rs", "packages/other/index.js"];
  const pair = [closurePair[1], "8fc00cdec42e26193244658b59c580ddc1f998f4"];
  const scanUpgrade = reviewedScanUpgrade(changedPaths, () => pair);
  const workspaces = crateWorkspaces(fileURLToPath(new URL("../../", import.meta.url)));
  const select = (paths) => selectRust({ changedPaths: paths, members: workspaces, scanUpgrade });
  assert.deepEqual(select(changedPaths).test, ["adapt-taste", "chat-bridge", "content-proof", "contrast", "decimal", "feed", "i18n"].map((n) => "rightkit-" + n));
  assert.deepEqual(selectNpm({ changedPaths, scanUpgrade, packages }).test, ["packages/ci", "packages/other"]);
  for (const other of [[null, pair[1]], [pair[0], null], [...pair].reverse()]) {
    assert.equal(reviewedScanUpgrade(changedPaths, () => other), false);
  }
  for (const file of ["scripts/ci/gate.mjs", ".github/workflows/ci.yml", "ci/shards.json"]) {
    const paths = [...changedPaths, file];
    assert.throws(() => select(paths), /global input/);
    assert.throws(() => selectNpm({ changedPaths: paths, scanUpgrade, packages }), /global input/);
  }
});

test("#2341 qualifies only the paired workflow and planner using the actual dependent graph", () => {
  const shards = "scripts/ci/shards.mjs";
  const workflow = ".github/workflows/ci.yml";
  const paths = [shards, workflow];
  const pairs = {
    [shards]: ["8fc00cdec42e26193244658b59c580ddc1f998f4", "52e61c0738cf3bc83150e67a3ba045a77e008e75"],
    [workflow]: ["648d7c27708ea2f53d5d3c8146138d550920523d", "855332c93b8d9ebf10944a3a458b802b5feadc2c"],
  };
  const scanUpgrade = reviewedScanUpgrade(paths, (p) => pairs[p]);
  const root = fileURLToPath(new URL("../../", import.meta.url));
  const workspaces = crateWorkspaces(root);
  const deps = pathDependencies(root, {}, workspaces);
  const select = (changedPaths) => selectRust({ changedPaths, scanUpgrade, members: workspaces, dependents: (names) => reverseDependents(names, deps) });
  assert.deepEqual(select(paths).test, ["rightkit-context-protocol", "rightkit-memory-core"]);
  assert.ok(select(paths).check.includes("rightkit-agent-server"));
  assert.throws(() => select([...paths, "scripts/ci/gate.mjs"]), /global input/);
  for (const file of paths) {
    assert.equal(reviewedScanUpgrade([file], (p) => pairs[p]), false);
    assert.equal(reviewedScanUpgrade(paths, (p) => p === file ? [pairs[p][0], null] : pairs[p]), false);
  }
});

test("#2337 requires the exact workflow, runner and weighted planner together", () => {
  const pairs = {
    "scripts/ci/gate.mjs": ["891e489583141ac92ca84fa9ae1b746d2466f086", "742488884e8828e6449b3fe5992a01682137765a"],
    "scripts/ci/shards.mjs": ["52e61c0738cf3bc83150e67a3ba045a77e008e75", "d0b43261f68ecd757b12d808a5e1c911344bf3d8"],
    ".github/workflows/ci.yml": ["855332c93b8d9ebf10944a3a458b802b5feadc2c", "8c8bbd52e2f34f0bbe5e0e3bcc56be588d17c813"],
  };
  const paths = Object.keys(pairs);
  const scanUpgrade = reviewedScanUpgrade(paths, (p) => pairs[p]);
  const workspaces = crateWorkspaces(fileURLToPath(new URL("../../", import.meta.url)));
  const select = (changedPaths) => selectRust({ changedPaths, scanUpgrade, members: workspaces });
  assert.deepEqual(select(paths).test, ["rightkit-agent-coding-tools", "rightkit-agent-engine-core", "rightkit-agent-engine-mobile-runtime", "rightkit-agent-server"]);
  assert.deepEqual(selectNpm({ changedPaths: paths, scanUpgrade, packages }).test, ["packages/ci"]);
  assert.throws(() => select([...paths, "ci/shards.json"]), /global input/);
  for (const file of paths) {
    assert.equal(reviewedScanUpgrade(paths.filter((f) => f !== file), (p) => pairs[p]), false);
    for (const i of [0, 1]) {
      assert.equal(reviewedScanUpgrade(paths, (p) => p === file ? pairs[p].with(i, null) : pairs[p]), false);
    }
  }
});
