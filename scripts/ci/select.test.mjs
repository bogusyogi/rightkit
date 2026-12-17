import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import * as select from "./select.mjs";

const { selectRust, selectNpm, selectByPaths, selectUnits, changedConfigCrates } = select;
const members = ["rightkit-chat-bridge", "other", "dependent"].map((name) => ({ name, dir: `crates/${name}` }));
const packages = ["ci", "other"].map((name) => ({ name: `@rightkit/${name}`, dir: `packages/${name}`, deps: [] }));

test("S33: select.mjs keeps no reviewed-blob table and no scanUpgrade mode", () => {
  assert.equal(select.reviewedScanUpgrade, undefined);
  const source = fs.readFileSync(new URL("./select.mjs", import.meta.url), "utf8");
  assert.doesNotMatch(source, /\b[0-9a-f]{40}\b/, "no git blob id");
  assert.doesNotMatch(source, /scanUpgrade|SCAN_UPGRADE|reviewedScanUpgrade/);
  // A caller that still passes scanUpgrade gets no exemption from true global refusals.
  assert.throws(() => selectRust({ changedPaths: ["rust-toolchain.toml"], scanUpgrade: true, members }), /global input/);
  assert.throws(() => selectNpm({ changedPaths: ["pnpm-lock.yaml"], scanUpgrade: true, packages }), /global input/);
});

test("S33: units are selected from changed paths alone; CI harness gets bounded smoke coverage; global refusals hold", () => {
  assert.deepEqual(selectRust({ changedPaths: ["crates/other/src/lib.rs"], members, dependents: () => new Set(["dependent"]) }), { all: false, test: ["other"], check: ["dependent"] });
  assert.deepEqual(selectRust({ changedPaths: ["crates/other/CHANGELOG.md"], members }), { all: false, test: [], check: [] });
  assert.deepEqual(selectRust({ changedPaths: [], members, all: true }), { all: true, test: ["dependent", "other", "rightkit-chat-bridge"], check: [] });
  assert.deepEqual(selectNpm({ changedPaths: ["packages/other/index.js"], packages }), { all: false, test: ["packages/other"] });
  assert.deepEqual(selectNpm({ changedPaths: ["scripts/ci/select.mjs"], packages }), { all: false, test: ["packages/ci"] });
  for (const harness of ["scripts/ci/gate.mjs", ".github/workflows/ci.yml", "scripts/ci/shards.mjs"]) {
    assert.deepEqual(selectRust({ changedPaths: [harness], members, dependents: () => new Set(["dependent"]) }), { all: false, test: ["rightkit-chat-bridge"], check: ["dependent"] });
    assert.deepEqual(selectNpm({ changedPaths: [harness], packages }), { all: false, test: ["packages/ci"] });
  }
  assert.deepEqual(selectByPaths({ changedPaths: ["a/x"], suites: [{ id: "s", paths: ["a"] }, { id: "t", paths: ["b"] }] }), ["s"]);
  assert.deepEqual([...changedConfigCrates({ rust: { a: 1 } }, { rust: { a: 2, b: 1 } })].sort(), ["a", "b"]);
  for (const global of [".rightgit.json", "ci/chrome-for-testing.json"]) {
    assert.throws(() => selectRust({ changedPaths: [global], members }), /Rust global input/);
    assert.throws(() => selectNpm({ changedPaths: [global], packages }), /npm global input/);
  }
  assert.throws(() => selectRust({ changedPaths: ["rust-toolchain.toml"], members }), /Rust global input/);
  assert.throws(() => selectNpm({ changedPaths: ["pnpm-lock.yaml"], packages }), /npm global input/);
  for (const name of ["selectUnits", "parseLock", "changedLockNames", "reach", "pnpmBuildClosureArgs"]) assert.equal(typeof select[name], "function", name);
});
