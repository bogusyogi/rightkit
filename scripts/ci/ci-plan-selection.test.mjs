import test from "node:test";
import assert from "node:assert/strict";
import { onlyNewFoldersExcluded, selectRust, selectNpm } from "./select.mjs";

const bridge = "rightkit-chat-bridge";
const members = [bridge, "dependent", "other", "unrelated"].map((name) => ({ name, dir: `crates/${name}` }));
const packages = ["config", "consumer", "other", "unrelated"].map((name) => ({
  name: `@rightkit/${name}`, dir: `packages/${name}`, deps: name === "consumer" ? ["@rightkit/config"] : [],
}));
const dependents = (names) => new Set(names.includes(bridge) ? ["dependent"] : []);
const rust = (changedPaths) => selectRust({ changedPaths, members, dependents });
const npm = (changedPaths) => selectNpm({ changedPaths, packages });

for (const file of ["ci-plan", "select", "gate-evidence", "ci-plan-command-coverage.test", "ci-plan-selection.test"]) {
  test(`planner change ${file} has bounded coverage in both registries`, () => {
    const paths = [`scripts/ci/${file}.mjs`];
    assert.deepEqual(rust(paths), { all: false, test: [bridge], check: ["dependent"] });
    assert.deepEqual(npm(paths), { all: false, test: ["packages/config"] });
  });
}

test("planning changes add coverage without dropping units or overriding global refusals", () => {
  const paths = ["scripts/ci/ci-plan.mjs", "scripts/ci/select.mjs", "crates/other/src/lib.rs", "packages/other/index.js"];
  assert.deepEqual(rust(paths), { all: false, test: ["other", bridge], check: ["dependent"] });
  assert.deepEqual(npm(paths), { all: false, test: ["packages/config", "packages/other"] });
  assert.deepEqual(npm([...paths, "packages/config/manifest.mjs"]).test, ["packages/config", "packages/consumer", "packages/other"]);
  for (const harness of ["scripts/ci/gate.mjs", ".github/workflows/ci.yml", "scripts/ci/shards.mjs"]) {
    assert.deepEqual(rust([...paths, harness]), { all: false, test: ["other", bridge], check: ["dependent"] });
    assert.deepEqual(npm([...paths, harness]), { all: false, test: ["packages/config", "packages/other"] });
  }
  for (const global of [".rightgit.json", "ci/chrome-for-testing.json"]) {
    for (const select of [rust, npm]) assert.throws(() => select([...paths, global]), /global input/);
  }
  assert.throws(() => selectRust({ changedPaths: paths, members: [] }), /requires rightkit-chat-bridge/);
  assert.throws(() => selectNpm({ changedPaths: paths, packages: [] }), /requires @rightkit\/config/);
});

test("pnpm-workspace.yaml is covered only when it excludes a folder the base did not have", () => {
  const file = (...lines) => ["packages:", "  - packages/*", "  - '!packages/old'", ...lines, "linkWorkspacePackages: true", ""].join("\n");
  const isNew = (dir) => dir === "packages/new";
  const covered = (next) => onlyNewFoldersExcluded(file(), next, isNew);
  assert.equal(covered(file("  # Deployed on its own.", "  - '!packages/new'")), true);
  assert.equal(covered(file("  - '!packages/was-there'")), false, "a package leaving the workspace changes its dependents");
  assert.equal(covered(file().replace("  - '!packages/old'\n", "")), false, "a package joining the workspace");
  assert.equal(covered(file("  - '!packages/new'").replace("Packages: true", "Packages: false")), false, "a setting");

  const paths = ["pnpm-workspace.yaml", "packages/other/src/index.ts"];
  assert.throws(() => npm(paths), /global input/);
  assert.deepEqual(selectNpm({ changedPaths: paths, packages, workspaceCovered: true }).test, ["packages/other"]);
  assert.throws(() => selectNpm({ changedPaths: [...paths, "pnpm-lock.yaml"], packages, workspaceCovered: true }), /global input/);
});
