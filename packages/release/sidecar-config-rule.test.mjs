import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { COMPILE_TIER_IDS, runRules } from "./app-check.mjs";

const good = { sidecars: [{ kind: "cargo-bin", package: "app-engine", manifestPath: "crates/engine/Cargo.toml" }] };
const check = (sidecars) => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "rk-sidecar-rule-"));
  try {
    fs.writeFileSync(path.join(root, "right-release.config.json"), JSON.stringify({ app: "x", sidecars }));
    return runRules({ root, files: ["right-release.config.json"], only: ["sidecar-config"] }).failures;
  } finally { fs.rmSync(root, { recursive: true, force: true }); }
};

test("G33: Class A refuses a sidecars block stage-sidecar would refuse at compile (rightkit#2087)", () => {
  assert.ok(COMPILE_TIER_IDS.has("sidecar-config"), "it runs in Class A for every app gate run");
  assert.deepEqual(check(good), []);
  const profiles = check({ ...good, profiles: { dev: "dev", release: "release" } });
  assert.equal(profiles.length, 1);
  assert.match(profiles[0].problem, /profiles is not allowed/);
  assert.match(check({ sidecars: [] })[0].problem, /non-empty array/);
  assert.match(check({ ...good, extra: 1 })[0].problem, /unknown key "extra"/);
});
