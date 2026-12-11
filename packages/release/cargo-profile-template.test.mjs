import assert from "node:assert/strict";
import { test } from "node:test";
import { checkManifestProfiles, loadCargoProfileTemplate } from "./cargo-profile-contract.mjs";

// Adrian's ruling K7 (orthic#35): every app's [profile.release] carries the template's keys, strip = "symbols" with panic = "unwind".

test("the template requires panic = \"unwind\" and strip = \"symbols\" in [profile.release]", () => {
  const template = loadCargoProfileTemplate();
  assert.deepEqual(template.release, { panic: "unwind", strip: "symbols" });
  assert.equal(template.releasePanic, "unwind");
  assert.equal(template.releaseStrip, "symbols");
});

test("an app's [profile.release] without strip, or with another strip value, is a finding; with both keys it is clean", () => {
  const template = loadCargoProfileTemplate();
  const rules = (release) => checkManifestProfiles({ profile: { release } }, template, "Cargo.toml").map((f) => `${f.rule}: ${f.message}`);
  assert.deepEqual(rules({ panic: "unwind" }), ['strip: [profile.release] strip must be "symbols" (found undefined)']);
  assert.deepEqual(rules({ panic: "unwind", strip: "debuginfo" }), ['strip: [profile.release] strip must be "symbols" (found "debuginfo")']);
  assert.deepEqual(rules({ panic: "unwind", strip: true }), ['strip: [profile.release] strip must be "symbols" (found true)']);
  assert.deepEqual(rules({ panic: "abort", strip: "symbols" }), ['panic: [profile.release] panic must be "unwind" (found "abort")']);
  assert.deepEqual(rules({ panic: "unwind", strip: "symbols", "opt-level": 3, lto: "thin" }), []);
  assert.equal(rules(undefined).length, 2, "no [profile.release] misses both keys");
});
