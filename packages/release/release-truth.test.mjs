import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { cargoVersionProblems, localAppDataPath, releaseChannelProblems, releaseIdentityProblems, releaseVersionProblems, requireAppReleaseVersion } from "./release-truth.mjs";

test("a module release config's version must be the app's package.json and Tauri one", (t) => {
  const appRoot = mkdtempSync(path.join(os.tmpdir(), "rk-release-version-"));
  t.after(() => rmSync(appRoot, { recursive: true, force: true }));
  mkdirSync(path.join(appRoot, "src-tauri"));
  const write = (file, version) => writeFileSync(path.join(appRoot, file), JSON.stringify({ version }));
  const check = () => requireAppReleaseVersion({ appRoot, product: "Example", app: "example", version: "1.2.3" });
  write("package.json", "1.2.3");
  write("src-tauri/tauri.conf.json", "../package.json");
  check();
  write("src-tauri/tauri.conf.json", "1.2.2");
  assert.throws(check, /right-release\.config\.mjs version 1\.2\.3: Tauri must use the package version/);
  write("src-tauri/tauri.conf.json", "1.2.3");
  write("package.json", "1.2.4");
  assert.throws(check, /Release identity disagrees with package\.json/);
});

test("a path under %LOCALAPPDATA% takes the variable, else the Windows profile default under the home folder", (t) => {
  const before = process.env.LOCALAPPDATA;
  t.after(() => { if (before === undefined) delete process.env.LOCALAPPDATA; else process.env.LOCALAPPDATA = before; });
  process.env.LOCALAPPDATA = path.join(os.tmpdir(), "local");
  assert.equal(localAppDataPath("Example", "example.exe"), path.join(os.tmpdir(), "local", "Example", "example.exe"));
  delete process.env.LOCALAPPDATA;
  assert.equal(localAppDataPath("Example"), path.join(os.homedir(), "AppData", "Local", "Example"));
});

const facts = (over = {}) => ({
  product: "Example",
  app: "example",
  version: "1.2.3",
  releaseConfig: { app: "example", version: "1.2.3" },
  tauriVersion: "../package.json",
  cargoManifests: { "src-tauri/Cargo.toml": '[package]\nname = "example"\nversion = "1.2.3"\n' },
  ...over,
});

test("one version everywhere passes, and each disagreement is named", () => {
  assert.deepEqual(releaseVersionProblems(facts()), []);
  assert.deepEqual(releaseVersionProblems(facts({ tauriVersion: "1.2.3" })), []);
  assert.deepEqual(releaseVersionProblems(facts({ releaseConfig: { app: "example", version: "1.2.2" } })), ["Release identity disagrees with package.json"]);
  assert.deepEqual(releaseVersionProblems(facts({ releaseConfig: { app: "other", version: "1.2.3" } })), ["Release identity disagrees with package.json"]);
  assert.deepEqual(releaseVersionProblems(facts({ tauriVersion: "1.2.2" })), ["Tauri must use the package version"]);
  assert.deepEqual(
    releaseVersionProblems(facts({ cargoManifests: { "src-tauri/cli/Cargo.toml": '[package]\nversion = "1.2.2"\n' } })),
    ["src-tauri/cli/Cargo.toml must use the package version 1.2.3, not 1.2.2"],
  );
});

test("a dependency's version is not taken for the crate's, and a missing one is a problem", () => {
  const cargoManifests = { "Cargo.toml": '[package]\nname = "example"\n\n[dependencies.serde]\nversion = "1.2.3"\n' };
  assert.deepEqual(releaseVersionProblems(facts({ cargoManifests })), ["Cargo.toml must use the package version 1.2.3, not undefined"]);
});

const channels = {
  mac: { installer: "Example.dmg", installerPrefix: "example/installers/mac/", updatePrefix: "example/updates/mac/" },
  win: { installer: "Example-setup.exe", installerPrefix: "example/installers/windows/", updatePrefix: "example/updates/windows/" },
};
const targets = () => ({
  mac: {
    artifacts: ["Example.dmg"],
    installer: { artifacts: [{ file: "Example.dmg", key: "example/installers/mac/Example.dmg" }] },
    updater: { artifacts: [{ file: "Example.tar.gz", signature: "Example.tar.gz.sig", key: "example/updates/mac/Example.tar.gz" }] },
  },
  win: {
    sign: { files: ["out/Example-setup.exe"] },
    installer: { artifacts: [{ file: "out/Example-setup.exe", key: "example/installers/windows/Example-setup.exe" }] },
    updater: { artifacts: [{ file: "out/Example-setup.exe", signature: "out/Example-setup.exe.sig", key: "example/updates/windows/Example-setup.exe" }] },
  },
});
const problemsAfter = (change) => {
  const changed = targets();
  change(changed);
  return releaseChannelProblems({ product: "Example", targets: changed, channels });
};

test("installer and updater keys on their channels pass, and each fault is named", () => {
  assert.deepEqual(problemsAfter(() => {}), []);
  assert.deepEqual(problemsAfter((t) => { t.mac.installer.artifacts[0].file = "Other.dmg"; }), ["Expected the mac installer Example.dmg"]);
  assert.deepEqual(problemsAfter((t) => { t.win.installer.artifacts[0].key = "example/updates/windows/x.exe"; }), ["Unexpected Example win installer channel"]);
  assert.deepEqual(problemsAfter((t) => { t.mac.updater.artifacts[0].key = "example/installers/mac/x"; }), ["Invalid Example mac update channel or signature"]);
  assert.deepEqual(problemsAfter((t) => { t.win.updater.artifacts[0].signature = "other.sig"; }), ["Invalid Example win update channel or signature"]);
  assert.deepEqual(problemsAfter((t) => { t.win.updater.artifacts = []; }), ["Invalid Example win update channel or signature"]);
  assert.deepEqual(problemsAfter((t) => { t.mac.artifacts = []; }), ["The Mac DMG must be a release artifact"]);
  assert.deepEqual(problemsAfter((t) => { t.win.sign.files = []; }), ["Windows signing must include the Example installer"]);
});

test("a check with no channel is refused, never passed", () => {
  assert.throws(() => releaseChannelProblems({ product: "Example", targets: targets(), channels: {} }), /needs a mac or win channel/);
});

test("a changed identity, provider, missing check or dropped forbidden name is each named", () => {
  const releaseConfig = {
    distribution: { provider: "r2-example" },
    buildInputs: { include: ["scripts/check.mjs"] },
    releaseSwitches: { forbid: [{ name: "MARKER" }, "PLAIN"] },
  };
  const facts = {
    product: "Example",
    tauriConfig: { productName: "Example", identifier: "app.example" },
    releaseConfig,
    productName: "Example",
    identifier: "app.example",
    provider: "r2-example",
    checkScript: "scripts/check.mjs",
    forbidden: ["MARKER", "PLAIN"],
  };
  assert.deepEqual(releaseIdentityProblems(facts), []);
  assert.deepEqual(releaseIdentityProblems({ ...facts, identifier: "app.other" }), ["Example bundle identity changed"]);
  assert.deepEqual(releaseIdentityProblems({ ...facts, provider: "r2-other" }), ["Example needs the r2-other update provider"]);
  assert.deepEqual(releaseIdentityProblems({ ...facts, checkScript: "scripts/gone.mjs" }), ["The product check is missing from build inputs"]);
  assert.deepEqual(releaseIdentityProblems({ ...facts, releaseConfig: { ...releaseConfig, releaseSwitches: { forbid: ["PLAIN"] } } }),
    ["The Example binary scan must forbid MARKER"]);
});

test("a Cargo manifest must carry the package version", () => {
  assert.deepEqual(cargoVersionProblems("1.2.3", { "Cargo.toml": '[package]\nname = "example"\nversion = "1.2.3"\n' }), []);
  assert.deepEqual(cargoVersionProblems("1.2.3", { "Cargo.toml": '[package]\nversion = "1.2.2"\n' }), ["Cargo.toml must use the package version 1.2.3, not 1.2.2"]);
});
