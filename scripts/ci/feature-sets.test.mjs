import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { CROSS_TARGETS } from "./cross-targets.mjs";
import { FEATURE_SET_HOSTS, allFeatureSets, crossFeatureSets, defaultCheckFeatureSets, featureSetEntries, hasHostScopedSets, hostFeatureSets, unlintedFeatures } from "./feature-sets.mjs";

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..");
const HOSTS = ["darwin", "win32", "linux"];
const scratch = ((root) => (fs.existsSync(root) ? root : os.tmpdir()))(process.platform === "win32" ? "D:\\scratch" : "/Volumes/D/scratch");

const SCOPED = {
  platforms: ["darwin", "win32"], platformsReason: "fixture",
  featureSets: [
    [],
    { features: ["--features", "metal"], hosts: ["darwin"], hostsReason: "metal is Apple-only" },
    { features: ["--features", "vulkan"], hosts: ["win32"], hostsReason: "vulkan needs the Vulkan SDK" },
  ],
  checkFeatureSets: [[]],
  unlintedFeatures: { regen: "rewrites checked-in files" },
};
const MANIFEST = `[package]\nname = "fx"\nversion = "0.1.0"\n[features]\ndefault = []\nmetal = []\nvulkan = []\nnative = []\nregen = []\n`;

test("FEATURE_SET_HOSTS is the host vocabulary of crate-level platforms (CROSS_TARGETS)", () => {
  assert.deepEqual([...FEATURE_SET_HOSTS].sort(), Object.keys(CROSS_TARGETS).sort());
});

test("normaliser: a list with no object entry is returned as the very same array, so every existing row and id is unchanged", () => {
  const entry = { featureSets: [[], ["--features", "a"]], checkFeatureSets: [["--all-features"]] };
  for (const platform of HOSTS) {
    assert.equal(hostFeatureSets(entry, platform), entry.featureSets);
    assert.equal(crossFeatureSets(entry, platform), entry.featureSets);
    assert.equal(allFeatureSets(entry), entry.featureSets);
    assert.equal(hostFeatureSets(entry, platform, "checkFeatureSets"), entry.checkFeatureSets);
  }
  assert.equal(hostFeatureSets({}, "darwin"), undefined);
  assert.equal(hasHostScopedSets(entry), false);
});

test("normaliser: object entries are filtered by host; scoped sets have no cross-target rows; coverage sees every set", () => {
  assert.deepEqual(hostFeatureSets(SCOPED, "darwin"), [[], ["--features", "metal"]]);
  assert.deepEqual(hostFeatureSets(SCOPED, "win32"), [[], ["--features", "vulkan"]]);
  assert.deepEqual(hostFeatureSets(SCOPED, "linux"), [[]]);
  for (const platform of HOSTS) assert.deepEqual(crossFeatureSets(SCOPED, platform), [[]]);
  assert.deepEqual(allFeatureSets(SCOPED), [[], ["--features", "metal"], ["--features", "vulkan"]]);
  assert.equal(hasHostScopedSets(SCOPED), true);
  assert.throws(() => hostFeatureSets(SCOPED, undefined, "featureSets", "fx"), /rust\.fx\.featureSets has host-scoped sets: the host's platform/);
});

test("normaliser: a malformed entry is refused loudly and names the crate", () => {
  const bad = (entry, pattern) => assert.throws(() => hostFeatureSets({ featureSets: [entry] }, "darwin", "featureSets", "fx-crate"), pattern);
  const good = { features: ["--features", "a"], hosts: ["darwin"], hostsReason: "why" };
  assert.deepEqual(featureSetEntries([good], "featureSets", "fx-crate"), [{ features: ["--features", "a"], hosts: ["darwin"] }]);
  bad("--features a", /rust\.fx-crate\.featureSets\[0\] must be an argv array or a \{ features, hosts, hostsReason \} object/);
  bad({ ...good, extra: 1 }, /rust\.fx-crate\.featureSets\[0\] has unknown key\(s\) extra/);
  bad({ ...good, features: "a" }, /rust\.fx-crate\.featureSets\[0\]\.features must be an argv array/);
  bad({ ...good, features: [""] }, /features must be an argv array of non-empty strings/);
  bad({ ...good, hosts: [] }, /rust\.fx-crate\.featureSets\[0\]\.hosts must be a non-empty list of distinct hosts from darwin, win32, linux/);
  bad({ ...good, hosts: undefined }, /\.hosts must be a non-empty list/);
  bad({ ...good, hosts: ["macos"] }, /\.hosts must be a non-empty list of distinct hosts/);
  bad({ ...good, hosts: ["darwin", "darwin"] }, /distinct hosts/);
  bad({ ...good, hostsReason: "  " }, /rust\.fx-crate\.featureSets\[0\] needs a non-empty hostsReason/);
  bad({ features: ["--features", "a"], hosts: ["darwin"] }, /needs a non-empty hostsReason/);
  assert.throws(() => allFeatureSets({ checkFeatureSets: [{ ...good, hosts: [] }] }, "checkFeatureSets", "fx-crate"), /rust\.fx-crate\.checkFeatureSets\[0\]\.hosts/);
  assert.throws(() => hasHostScopedSets({ featureSets: [[], { ...good, hostsReason: "" }] }, "fx-crate"), /fx-crate/);
});
