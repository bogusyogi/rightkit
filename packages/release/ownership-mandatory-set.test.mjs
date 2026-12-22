import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { checkApp } from "./ownership-mandatory-set.mjs";
import { evaluateQaAdoption } from "./qa-contract.mjs";

const qaOwners = (dependency, profile = "desktop") => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "rk-mandatory-"));
  try {
    fs.writeFileSync(path.join(root, "Cargo.toml"), `[package]\nname = "demo-dev"\nversion = "0.1.0"\n\n[dependencies]\n${dependency}\n`);
    return checkApp(root, { profile }).owners.filter((owner) => owner.rows.includes("M20")).map((owner) => [owner.owner, owner.status]);
  } finally { fs.rmSync(root, { recursive: true, force: true }); }
};

test("rightkit-qa-host in the app's dev entry stands in for the old QA packages", () => {
  assert.deepEqual(qaOwners('rightkit-qa-host = "=0.1.0"'), [["rightkit-qa-host", "ok"]]);
  assert.deepEqual(qaOwners('rightkit-qa-host = "=0.1.0"', "cli"), [["rightkit-qa-host", "ok"]]);
});

test("without it the old QA packages are still asked for", () => {
  const missing = [["@rightkit/qa", "missing"], ["@rightkit/qa-chrome", "missing"], ["rightkit-qa", "missing"]];
  assert.deepEqual(qaOwners('serde = "1"').sort(), missing);
  assert.deepEqual(qaOwners('rightkit-qa-host = { path = "../qa-host" }').sort(), missing);
});

test("packaging's adoption check takes the published rightkit-qa-host, and nothing local, as the app's QA lane", () => {
  const adoption = (line) => evaluateQaAdoption({ appRoot: "/app", app: "demo" }, {
    manifests: ["dev/Cargo.toml"], readFile: () => `[dependencies]\n${line}\n`, exists: () => false, nativeAppleLanes: [], remote: () => null, versions: {},
  });
  assert.deepEqual(adoption('rightkit-qa-host = "=0.1.0"').refusals, []);
  assert.deepEqual(adoption('rightkit-qa-host = "=0.1.0"').lane, ["rightkit-qa-host"]);
  for (const line of ['serde = "1"', 'rightkit-qa-host = { path = "../qa-host" }']) assert.match(adoption(line).refusals.join(), /has no QA lane/);
});
