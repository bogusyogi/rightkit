// RightKit's own test app may be built from its checkout's crates by path; nothing else may, and a seal made that way is never uploaded.
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { TEST_SEAL_REFUSED, inRepoCheckout, inRepoCrateVersions, inRepoSourcesFor, isInRepoCratePath, isInRepoPackageLink, testSealSources } from "./in-repo-app.mjs";
import { assertPublishedRightKitCargoDependencies } from "./cargo-contract.mjs";
import { collectLockedRightKit, coverageProblems, declaredRightKitDependencies, registryManifestFields, snapshotDigest } from "./rightkit-registry-resolver.mjs";
import { verifySealedRelease } from "./release-state.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const checkout = path.resolve(here, "..", "..");
// A checkout laid out like RightKit's, with one crate, the test app and one other app that copies the test app's files.
function scene() {
  const dir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "rk-in-repo-")));
  const write = (rel, text) => { fs.mkdirSync(path.dirname(path.join(dir, rel)), { recursive: true }); fs.writeFileSync(path.join(dir, rel), text); };
  write("scripts/preflight.mjs", "");
  write("packages/release/package.json", '{ "name": "@rightkit/release", "version": "0.0.1" }');
  write("packages/theme/package.json", '{ "name": "@rightkit/theme", "version": "1.0.0" }');
  write("outside/theme/package.json", '{ "name": "@rightkit/theme", "version": "1.0.0" }');
  write("crates/rightkit-a/Cargo.toml", '[package]\nname = "rightkit-a"\nversion = "1.2.3"\n\n[dependencies]\nname = "x"\n');
  const lock = (version) => `version = 4\n\n[[package]]\nname = "rightkit-a"\nversion = "${version}"\n\n[[package]]\nname = "app"\nversion = "0.1.0"\ndependencies = ["rightkit-a"]\n`;
  const manifest = '[package]\nname = "app"\nversion = "0.1.0"\n\n[dependencies]\nrightkit-a = { path = "../crates/rightkit-a" }\n';
  for (const app of ["e2e-app", "other-app"]) { write(`${app}/Cargo.toml`, manifest); write(`${app}/Cargo.lock`, lock("1.2.3")); }
  const packageDir = path.join(dir, "packages", "release");
  fs.mkdirSync(packageDir, { recursive: true });
  return { dir, write, lock, at: (rel) => path.join(dir, rel), here: packageDir, done: () => fs.rmSync(dir, { recursive: true, force: true }) };
}
const owned = { cargo: new Set(["rightkit-a"]), npm: new Set() };

test("only e2e-app of the checkout this package runs from is the test app; an installed package and any other folder are not", () => {
  const s = scene();
  try {
    assert.equal(inRepoCheckout(s.at("e2e-app"), { here: s.here }), s.dir);
    assert.equal(inRepoCheckout(s.at("other-app"), { here: s.here }), null);
    assert.equal(inRepoCheckout(s.dir, { here: s.here }), null);
    assert.equal(inRepoCheckout(s.at("e2e-app"), { here: path.join(s.dir, "e2e-app", "node_modules", "@rightkit", "release") }), null, "a published package in node_modules never qualifies");
    assert.equal(inRepoCheckout(s.at("e2e-app"), { here: path.join(s.dir, "elsewhere", "packages", "release") }), null, "a packages/release folder without the checkout's own files does not qualify");
    assert.deepEqual([...inRepoCrateVersions(s.dir)], [["rightkit-a", "1.2.3"]]);
    // Inside a gate step the package runs from the gate's snapshot; the checkout the snapshot was taken from is the same RightKit.
    const origin = path.join(s.dir, "origin");
    assert.equal(inRepoCheckout(path.join(origin, "e2e-app"), { here: s.here, split: { snapshot: s.dir, checkout: origin } }), origin);
    assert.equal(inRepoCheckout(s.at("e2e-app"), { here: s.here, split: { snapshot: s.dir, checkout: origin } }), s.dir);
    assert.equal(inRepoCheckout(path.join(origin, "other-app"), { here: s.here, split: { snapshot: s.dir, checkout: origin } }), null);
    assert.equal(inRepoCheckout(path.join(origin, "e2e-app"), { here: s.here, split: { snapshot: path.join(s.dir, "elsewhere"), checkout: origin } }), null, "a snapshot that is not the tree this package runs from names no checkout");
    assert.equal(inRepoCheckout(path.join(origin, "e2e-app"), { here: s.here, split: null }), null);
    assert.equal(inRepoSourcesFor(s.at("other-app"), { here: s.here }), null);
    // The real thing: this repository's own test app is one, and an app outside the repository is not.
    assert.equal(inRepoCheckout(path.join(checkout, "e2e-app")), checkout);
    assert.equal(inRepoCheckout(s.at("e2e-app")), null);
  } finally { s.done(); }
});

test("the test app's path crate is a source, not a refused pin; the same files in any other app are refused as before", () => {
  const s = scene();
  try {
    const inRepo = inRepoSourcesFor(s.at("e2e-app"), { here: s.here });
    const testApp = collectLockedRightKit(s.at("e2e-app"), owned, { inRepo });
    assert.deepEqual(testApp.entries, []);
    assert.deepEqual(testApp.inRepoSources, [{ ecosystem: "npm", name: "@rightkit/release", version: "0.0.1" }, { ecosystem: "cargo", name: "rightkit-a", version: "1.2.3" }]);
    assert.deepEqual(coverageProblems(declaredRightKitDependencies(s.at("e2e-app"), owned, [], { inRepo }), testApp.entries), []);
    const other = collectLockedRightKit(s.at("other-app"), owned, { inRepo: inRepoSourcesFor(s.at("other-app"), { here: s.here }) });
    assert.deepEqual(other.inRepoSources, []);
    assert.deepEqual(other.entries.map((e) => [e.name, e.source]), [["rightkit-a", null]], "kept as a pin, which the registry rule refuses for its path source");
    // A lock that names a version the checkout does not hold is not the checkout's crate: it stays a refused pin.
    s.write("e2e-app/Cargo.lock", s.lock("9.9.9"));
    const stale = collectLockedRightKit(s.at("e2e-app"), owned, { inRepo });
    assert.deepEqual(stale.inRepoSources.map((row) => row.name), ["@rightkit/release"], "the build is still a test seal; the stale crate is not one of its sources");
    assert.deepEqual(stale.entries.map((e) => [e.name, e.version, e.source]), [["rightkit-a", "9.9.9", null]]);
  } finally { s.done(); }
});

test("a link or path is the checkout's own package or crate only when it really lands there under the same name", () => {
  const s = scene();
  try {
    const inRepo = inRepoSourcesFor(s.at("e2e-app"), { here: s.here });
    const link = (name, specifier, from = inRepo) => isInRepoPackageLink(from, { appRoot: s.at("e2e-app"), name, specifier });
    assert.equal(link("@rightkit/theme", "link:../packages/theme"), true);
    assert.equal(link("@rightkit/other", "link:../packages/theme"), false, "the folder holds another package");
    assert.equal(link("@rightkit/theme", "link:../outside/theme"), false, "outside packages/");
    assert.equal(link("@rightkit/theme", "link:../packages/../outside/theme"), false);
    assert.equal(link("@rightkit/theme", "file:../packages/theme"), false);
    assert.equal(link("@rightkit/theme", "1.0.0"), false);
    assert.equal(link("@rightkit/theme", "link:../packages/theme", null), false, "any other app");
    assert.equal(isInRepoCratePath(inRepo, { name: "rightkit-a", cratePath: s.at("crates/rightkit-a") }), true);
    assert.equal(isInRepoCratePath(inRepo, { name: "rightkit-a", cratePath: s.at("outside/theme") }), false);
    assert.equal(isInRepoCratePath(inRepo, { name: "rightkit-zzz", cratePath: s.at("crates/rightkit-a") }), false);
    assert.equal(isInRepoCratePath(null, { name: "rightkit-a", cratePath: s.at("crates/rightkit-a") }), false);
    // The cargo rule itself: the test app's path crate passes, the same dependency in any other app is refused as before.
    const dependency = { name: "rightkit-a", req: "*", source: null, path: s.at("crates/rightkit-a") };
    const published = new Map([["rightkit-a", new Set(["1.2.3"])]]);
    assert.equal(assertPublishedRightKitCargoDependencies([dependency], published, "app", { inRepo }), 0);
    assert.throws(() => assertPublishedRightKitCargoDependencies([dependency], published, "app"), /rightkit-a must use exact crates\.io versions/);
  } finally { s.done(); }
});

test("a sealed release that names in-repo sources is refused unless the reader says it takes a test seal", () => {
  const dir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "rk-test-seal-")));
  try {
    const snapshot = { schema: 1, mode: "admission", observedAt: "2026-12-19T00:00:00.000Z", registries: {}, policyRevision: "p", lockFiles: [], entries: [], latest: [], inRepoSources: [{ ecosystem: "cargo", name: "rightkit-a", version: "1.2.3" }] };
    snapshot.digest = snapshotDigest(snapshot);
    const manifest = { schema: 1, checkpoints: ["sealed"], files: [], ...registryManifestFields(snapshot, "0.6.120") };
    assert.deepEqual(testSealSources(manifest), snapshot.inRepoSources);
    assert.deepEqual(testSealSources({ schema: 1 }), []);
    fs.writeFileSync(path.join(dir, "release-manifest.json"), JSON.stringify(manifest));
    const refusal = (options) => { try { verifySealedRelease(dir, options); return null; } catch (error) { return error.message; } };
    assert.ok(refusal()?.includes(TEST_SEAL_REFUSED), refusal());
    assert.ok(refusal({ allowTestSeal: false })?.includes("never uploaded or published"));
    assert.equal(refusal({ allowTestSeal: true }), null, "the build and installed QA read it");
    // The list is inside the snapshot's own digest: taking it out of a sealed manifest to pass as an ordinary seal is caught.
    const stripped = structuredClone(manifest);
    delete stripped.rightkitRegistry.snapshot.inRepoSources;
    fs.writeFileSync(path.join(dir, "release-manifest.json"), JSON.stringify(stripped));
    assert.match(refusal(), /snapshot digest does not match its content/);
  } finally { fs.rmSync(dir, { recursive: true, force: true }); }
});
