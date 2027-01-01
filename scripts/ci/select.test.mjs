import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import * as select from "./select.mjs";

const { selectRust, selectNpm, selectByPaths, selectUnits, changedConfigCrates } = select;
const members = ["rightkit-chat-bridge", "other", "dependent"].map((name) => ({ name, dir: `crates/${name}` }));
const packages = ["config", "other"].map((name) => ({ name: `@rightkit/${name}`, dir: `packages/${name}`, deps: [] }));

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
  assert.deepEqual(selectNpm({ changedPaths: ["scripts/ci/select.mjs"], packages }), { all: false, test: ["packages/config"] });
  for (const harness of ["scripts/ci/gate.mjs", ".github/workflows/ci.yml", "scripts/ci/shards.mjs"]) {
    assert.deepEqual(selectRust({ changedPaths: [harness], members, dependents: () => new Set(["dependent"]) }), { all: false, test: ["rightkit-chat-bridge"], check: ["dependent"] });
    assert.deepEqual(selectNpm({ changedPaths: [harness], packages }), { all: false, test: ["packages/config"] });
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

test("A workflow-only merge runs both native smoke units and keeps any changed products", () => {
  for (const file of [".github/workflows/lost-runner.yml", ".github/workflows/crate-loop.yml", ".github/scripts/install-gate-release.sh", "scripts/ci/crate-loop.mjs"]) {
    const changedPaths = [file, "docs/CI.md"];
    assert.deepEqual(selectRust({ changedPaths, members }).test, ["rightkit-chat-bridge"], file);
    assert.deepEqual(selectNpm({ changedPaths, packages }).test, ["packages/config"], file);
    changedPaths.push("crates/other/src/lib.rs", "packages/other/index.js");
    assert.deepEqual(selectRust({ changedPaths, members }).test, ["other", "rightkit-chat-bridge"], file);
    assert.deepEqual(selectNpm({ changedPaths, packages }).test, ["packages/config", "packages/other"], file);
  }
  assert.deepEqual(selectRust({ changedPaths: ["docs/CI.md"], members }).test, []);
  assert.deepEqual(selectNpm({ changedPaths: ["docs/CI.md"], packages }).test, []);
});

// A pnpm v9 lockfile in its fixed layout: a configDependencies document, then importers, packages and snapshots.
const pnpmLock = ({ pm = "12.29.0", left = "4.0.0", leftIntegrity = "sha512-a", alias = "6.0.3" } = {}) => `---
lockfileVersion: '9.0'

importers:

  .:
    packageManagerDependencies:
      pnpm:
        specifier: ${pm}
        version: ${pm}

---
lockfileVersion: '9.0'

importers:

  .:
    devDependencies:
      tool:
        specifier: ^1.0.0
        version: 1.0.0

  packages/config:
    dependencies:
      '@scope/mid':
        specifier: ^2.0.0
        version: 2.0.0(peer@1.0.0)

  packages/other:
    dependencies:
      '@rightkit/config':
        specifier: 0.1.0
        version: link:../config
      old:
        specifier: npm:typescript@${alias}
        version: typescript@${alias}

packages:

  '@scope/mid@2.0.0':
    resolution: {integrity: sha512-m}

  left-pad@${left}:
    resolution: {integrity: ${leftIntegrity}}

  peer@1.0.0:
    resolution: {integrity: sha512-p}

  tool@1.0.0:
    resolution: {integrity: sha512-t}

  typescript@${alias}:
    resolution: {integrity: sha512-ts}

snapshots:

  '@scope/mid@2.0.0(peer@1.0.0)':
    dependencies:
      left-pad: ${left}
      peer: 1.0.0

  left-pad@${left}: {}

  peer@1.0.0: {}

  tool@1.0.0: {}

  typescript@${alias}: {}
`;

test("a pnpm-lock.yaml change selects the packages whose locked closure changed, never every unit", () => {
  const { parsePnpmLock, changedPnpmImporters } = select;
  const lock = parsePnpmLock(pnpmLock());
  assert.deepEqual([...lock.importers.get("packages/config").refs], ["@scope/mid@2.0.0(peer@1.0.0)"]);
  assert.deepEqual([...lock.importers.get("packages/other").refs], ["typescript@6.0.3"], "link: is the workspace, an alias names its target");
  assert.deepEqual([...lock.entries.get("@scope/mid@2.0.0(peer@1.0.0)").refs].sort(), ["left-pad@4.0.0", "peer@1.0.0"]);
  for (const [k, e] of lock.entries) for (const r of e.refs) assert.ok(lock.entries.has(r), `${k} -> ${r}`);
  assert.deepEqual(changedPnpmImporters(pnpmLock(), pnpmLock()), { config: false, dirs: new Set() });
  // A transitive integrity change reaches packages/config through @scope/mid; a dependent then follows from deps.
  const transitive = changedPnpmImporters(pnpmLock(), pnpmLock({ leftIntegrity: "sha512-b" }));
  assert.deepEqual(transitive, { config: false, dirs: new Set(["packages/config"]) });
  assert.deepEqual(selectNpm({ changedPaths: ["pnpm-lock.yaml"], packages: [packages[0], { ...packages[1], deps: ["@rightkit/config"] }], lockImporters: transitive }), { all: false, test: ["packages/config", "packages/other"] });
  assert.deepEqual(changedPnpmImporters(pnpmLock(), pnpmLock({ alias: "6.0.4" })).dirs, new Set(["packages/other"]));
  // The configDependencies document (pnpm itself) and an importer that is no package unit stay global inputs.
  const pm = changedPnpmImporters(pnpmLock(), pnpmLock({ pm: "12.30.0" }));
  assert.equal(pm.config, true);
  assert.throws(() => selectNpm({ changedPaths: ["pnpm-lock.yaml"], packages, lockImporters: pm }), /npm global input/);
  assert.throws(() => selectNpm({ changedPaths: ["pnpm-lock.yaml"], packages, lockImporters: { config: false, dirs: new Set([".", "packages/config"]) } }), /npm global input/);
  assert.throws(() => selectNpm({ changedPaths: ["pnpm-lock.yaml", "package.json"], packages, lockImporters: transitive }), /npm global input/);
});

test("a changed shared entry of the root Cargo.toml selects the crates that inherit it, and only those", () => {
  const root = (dependencies, more = {}) => ({ workspace: { members: ["crates/*"], dependencies, ...more } });
  const members = [
    { name: "plain", manifest: { dependencies: { tokio: { workspace: true } } } },
    { name: "dev", manifest: { "dev-dependencies": { tokio: { workspace: true, features: ["test-util"] } } } },
    { name: "target", manifest: { target: { "cfg(windows)": { dependencies: { tokio: { workspace: true } } } } } },
    { name: "own", manifest: { dependencies: { tokio: "1", serde: { workspace: true } } } },
  ];
  const pick = (a, b) => [...select.sharedManifestChange(a, b, members)].sort();
  const before = root({ tokio: { version: "1", features: ["rt"] }, serde: "1" });
  assert.deepEqual(pick(before, root({ tokio: { version: "1", features: ["rt", "fs"] }, serde: "1" })), ["dev", "plain", "target"]);
  assert.deepEqual(pick(before, root({ serde: "1" })), ["dev", "plain", "target"], "a removed entry");
  assert.deepEqual(pick(before, root({ tokio: { version: "1", features: ["rt"] }, serde: "1", anyhow: "1" })), [], "an entry nobody inherits");
  assert.deepEqual(pick(before, root(before.workspace.dependencies, { members: ["crates/*", "tools"] })), [], "the list of members");
  // What every crate builds with is refused, not passed over.
  assert.throws(() => pick(before, { ...before, profile: { release: { lto: true } } }), /changes profile/);
  assert.throws(() => pick(before, root(before.workspace.dependencies, { resolver: "3" })), /changes workspace\.resolver/);
});

test("a changed third-party version in Cargo.lock tests its direct users and checks all it reaches", () => {
  const lock = (versions, extra = "") => select.parseLock(`${[
    ["near", "0.1.0", "", ["wire"]], ["far", "0.1.0", "", ["near"]], ["through", "0.1.0", "", ["outer"]], ["apart", "0.1.0", "", ["other"]],
    ["outer", "1.0.0", "registry", ["wire"]], ["wire", "1.0.0", "registry", []], ["other", "1.0.0", "registry", []],
  ].map(([name, version, source, deps]) => `[[package]]\nname = "${name}"\nversion = "${versions[name] ?? version}"\n${source && `source = "${source}"\n`}dependencies = [\n${deps.map((d) => ` "${d}",\n`).join("")}]\n`).join("\n")}${extra}`);
  const members = ["near", "far", "through", "apart"];
  const of = (next) => { const c = select.lockChange(lock({}), next, members); return [[...c.test].sort(), [...c.check].sort(), c.unreached]; };
  assert.deepEqual(of(lock({ wire: "1.0.1" })), [["near"], ["far", "through"], []]);
  assert.deepEqual(of(lock({ near: "0.1.1" })), [[], [], []], "our own crate: its directory says it");
  assert.deepEqual(of(lock({}, '\n[[package]]\nname = "loose"\nversion = "1.0.0"\nsource = "registry"\n')), [[], [], ["loose"]]);
  const rows = ["near", "far", "apart"].map((name) => ({ name, dir: `crates/${name}` }));
  assert.deepEqual(selectRust({ changedPaths: ["Cargo.lock"], members: rows, configChanged: new Set(["near"]), lockChecked: new Set(["far", "near"]) }), { all: false, test: ["near"], check: ["far"] });
});

// Cargo.lock dependency strings disambiguate versions and sources when more than one package shares a name.
const exactLock = (rows) => select.parseLock(rows.map(([name, version, source, deps = [], checksum]) => `[[package]]\nname = "${name}"\nversion = "${version}"\n${source ? `source = "${source}"\n` : ""}${checksum ? `checksum = "${checksum}"\n` : ""}dependencies = [\n${deps.map((d) => ` "${d}",\n`).join("")}\n]\n`).join("\n"));
const exactSelection = (before, after, members) => { const r = select.lockChange(exactLock(before), exactLock(after), members); return [[...r.test].sort(), [...r.check].sort(), r.unreached]; };

test("Cargo.lock selection follows versioned package identities, not unrelated generations of the same name", () => {
  const rows = (version) => [["modern", "1", "", [`wire ${version}`]], ["legacy", "1", "", ["wire 1"]], ["far-modern", "1", "", ["modern"]], ["far-legacy", "1", "", ["legacy"]], ["wire", "1", "registry"], ["wire", version, "registry"]];
  assert.deepEqual(exactSelection(rows("2"), rows("3"), ["modern", "legacy", "far-modern", "far-legacy"]), [["modern"], ["far-modern"], []]);
});

test("Cargo.lock selection follows source identities and recognizes a removed dependency", () => {
  const lock = (checksum) => [["first", "1", "", ["wire 1 (registry-a)"]], ["second", "1", "", ["wire 1 (registry-b)"]], ["wire", "1", "registry-a", [], checksum], ["wire", "1", "registry-b"]];
  assert.deepEqual(exactSelection(lock("old"), lock("new"), ["first", "second"]), [["first"], [], []]);
  assert.deepEqual(exactSelection([["near", "1", "", ["wire"]], ["far", "1", "", ["near"]], ["wire", "1", "registry"]], [["near", "1", ""], ["far", "1", "", ["near"]]], ["near", "far"]), [["near"], ["far"], []]);
});

test("Cargo.lock selection ignores a changed spelling of an unchanged edge, but refuses unresolved or ambiguous package identities", () => {
  const before = [["near", "1", "", ["wire"]], ["wire", "1", "registry"]];
  const after = [["near", "1", "", ["wire 1"]], ["wire", "1", "registry"], ["wire", "2", "registry"]];
  assert.deepEqual(exactSelection(before, after, ["near"]), [[], [], ["wire"]]);
  assert.throws(() => exactSelection(before, [["near", "1", "", ["wire"]], ["wire", "1", "registry"], ["wire", "2", "registry"]], ["near"]), /ambiguous|unresolved/);
  assert.throws(() => exactSelection(before, [["near", "1", "", ["missing"]], ["wire", "1", "registry"]], ["near"]), /ambiguous|unresolved/);
});

test("Cargo.lock selection checks a repointed transitive edge and tests a repointed direct edge even when both versions already existed", () => {
  const rows = (version) => [["near", "1", "", ["outer"]], ["direct", "1", "", [`wire ${version}`]], ["far", "1", "", ["near"]], ["outer", "1", "registry", [`wire ${version}`]], ["wire", "1", "registry"], ["wire", "2", "registry"]];
  assert.deepEqual(exactSelection(rows("1"), rows("2"), ["near", "direct", "far"]), [["direct"], ["far", "near"], []]);
  assert.throws(() => select.lockChange(exactLock([]), exactLock(rows("1")), ["near"]), /no package identities/);
});
