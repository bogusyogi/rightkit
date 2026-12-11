import assert from "node:assert/strict";
import { test } from "node:test";
import { checkManifestProfiles, loadCargoProfileTemplate } from "./cargo-profile-contract.mjs";

// Adrian's ruling, Option B (11 Dec 2026): every compiled workspace's [profile.release] is exactly strip = "symbols"
// (panic = "unwind" may stay); every other key is refused, even at Cargo's default.

test("the template requires exactly strip = \"symbols\" in [profile.release]", () => {
  const template = loadCargoProfileTemplate();
  assert.deepEqual(template.release, { strip: "symbols" });
  assert.equal(template.releaseStrip, "symbols");
});

test("[profile.release] without strip, or with another strip value, is a finding; strip alone or with panic = \"unwind\" is clean", () => {
  const template = loadCargoProfileTemplate();
  const rules = (release) => checkManifestProfiles({ profile: { release } }, template, "Cargo.toml").map((f) => `${f.rule}: ${f.message}`);
  assert.deepEqual(rules({ panic: "unwind" }), ['strip: [profile.release] strip must be "symbols" (found undefined)']);
  assert.deepEqual(rules({ strip: "debuginfo" }), ['strip: [profile.release] strip must be "symbols" (found "debuginfo")']);
  assert.deepEqual(rules({ strip: true }), ['strip: [profile.release] strip must be "symbols" (found true)']);
  assert.deepEqual(rules({ strip: "symbols" }), []);
  assert.deepEqual(rules({ panic: "unwind", strip: "symbols" }), []);
  assert.equal(rules(undefined).length, 1, "no [profile.release] misses strip");
});

test("every other release key is refused, even one set to Cargo's own default, and panic = \"abort\" is not the optional panic = \"unwind\"", () => {
  const template = loadCargoProfileTemplate();
  const rules = (release) => checkManifestProfiles({ profile: { release } }, template, "Cargo.toml").map((f) => f.rule);
  for (const extra of [{ lto: false }, { lto: "thin" }, { "opt-level": 3 }, { "codegen-units": 16 }, { debug: false }, { debug: 0 }, { incremental: false }, { "overflow-checks": false }, { "debug-assertions": false }, { panic: "abort" }]) {
    assert.deepEqual(rules({ strip: "symbols", ...extra }), ["profile-release-override"], JSON.stringify(extra));
  }
});

test("any other profile table and the retired release-iterate profile are refused", () => {
  const template = loadCargoProfileTemplate();
  const rules = (profile) => checkManifestProfiles({ profile }, template, "Cargo.toml").map((f) => f.rule);
  assert.deepEqual(rules({ release: { strip: "symbols" }, dev: { "opt-level": 1 } }), ["profile-extra"]);
  assert.deepEqual(rules({ release: { strip: "symbols" }, test: {} }), ["profile-extra"]);
  assert.deepEqual(rules({ release: { strip: "symbols" }, "release-iterate": { inherits: "release" } }), ["retired-profile"]);
});
