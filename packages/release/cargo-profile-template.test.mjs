import assert from "node:assert/strict";
import { test } from "node:test";
import { checkManifestProfiles, loadCargoProfileTemplate } from "./cargo-profile-contract.mjs";

// Adrian's rulings K7 (orthic#35), K10 and K17: one release profile for the suite. Every app's [profile.release]
// carries the template's keys, strip = "symbols" with panic = "unwind", and nothing that departs from Cargo's defaults.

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
  assert.deepEqual(rules({ panic: "unwind", strip: "symbols" }), []);
  assert.equal(rules(undefined).length, 2, "no [profile.release] misses both keys");
});

test("K17: no LTO and 16 codegen units; Cargo's defaults may be written out, and anything else is a finding", () => {
  const template = loadCargoProfileTemplate();
  const base = { panic: "unwind", strip: "symbols" };
  const refused = (extra) => checkManifestProfiles({ profile: { release: { ...base, ...extra } } }, template, "Cargo.toml").map((f) => `${f.rule}: ${f.message}`);
  const override = (key, value) => [`profile-release-override: [profile.release] sets ${key} = ${JSON.stringify(value)}; the suite has one release profile (K10, K17), and a key outside it also splits cross-app crate seeding; remove it`];
  assert.deepEqual(refused({ "opt-level": 3, lto: false, "codegen-units": 16, debug: false, incremental: false, "overflow-checks": false, "debug-assertions": false }), [], "Cargo's defaults, written out");
  assert.deepEqual(refused({ debug: 0 }), []);
  // K13's thin LTO and the October ruling for one codegen unit (#163) are superseded by K17.
  assert.deepEqual(refused({ lto: "thin" }), override("lto", "thin"));
  assert.deepEqual(refused({ lto: "fat" }), override("lto", "fat"));
  assert.deepEqual(refused({ lto: true }), override("lto", true));
  // K17's "no LTO" is Cargo's default, lto = false. "off" (no thin-local LTO either) is another setting.
  assert.deepEqual(refused({ lto: "off" }), override("lto", "off"));
  assert.deepEqual(refused({ "codegen-units": 1 }), override("codegen-units", 1));
  // The other defaults stay suite-wide (K10): one app does not change them.
  assert.deepEqual(refused({ "opt-level": "s" }), override("opt-level", "s"));
  assert.deepEqual(refused({ "overflow-checks": true }), override("overflow-checks", true));
  // A release build carries no line tables: debug passes only as false or 0, and a key the contract does not
  // list is refused at any value.
  assert.deepEqual(refused({ debug: "line-tables-only" }), override("debug", "line-tables-only"));
  assert.deepEqual(refused({ debug: 1 }), override("debug", 1));
  assert.deepEqual(refused({ "split-debuginfo": "packed" }), override("split-debuginfo", "packed"));
  assert.deepEqual(refused({ "split-debuginfo": "off" }), override("split-debuginfo", "off"));
});
