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

const crate = (name, version, dependencies = [], source = "registry+https://github.com/rust-lang/crates.io-index") =>
  `[[package]]\nname = "${name}"\nversion = "${version}"\n${source ? `source = "${source}"\n` : ""}dependencies = [${dependencies.map((d) => `"${d}"`).join(", ")}]\n`;
const database = (manifest, packages) => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "rk-mandatory-"));
  try {
    fs.mkdirSync(path.join(root, "src-tauri/core"), { recursive: true });
    fs.writeFileSync(path.join(root, "src-tauri/core/Cargo.toml"), `[package]\nname = "demo"\nversion = "0.1.0"\n\n${manifest}\n`);
    if (packages) fs.writeFileSync(path.join(root, "src-tauri/Cargo.lock"), `version = 4\n\n${packages.join("\n")}`);
    const { status, carriedBy } = checkApp(root, { profile: "desktop" }).owners.find((owner) => owner.owner === "rightkit-db");
    return carriedBy ? [status, carriedBy] : [status];
  } finally { fs.rmSync(root, { recursive: true, force: true }); }
};
const engine = '[dependencies]\nrightkit-mail-engine = "=0.1.0"';
const store = (db) => [crate("rightkit-mail-engine", "0.1.0", ["rightkit-mail-store"]), crate("rightkit-mail-store", "0.3.0", ["rightkit-db"]), crate("rightkit-db", db)];

test("an owner the committed Cargo.lock reaches through a published RightKit crate counts as adopted", () => {
  assert.deepEqual(database(engine, store("0.5.13")), ["ok", "rightkit-mail-engine"]);
});

test("the owner's minimum version holds on the locked version", () => {
  assert.deepEqual(database(engine, store("0.4.9")), ["below-required", "rightkit-mail-engine"]);
  assert.deepEqual(database(engine, [
    crate("rightkit-mail-engine", "0.1.0", ["rightkit-db 0.5.13", "rightkit-mail-store"]), crate("rightkit-mail-store", "0.3.0", ["rightkit-db 0.4.9"]),
    crate("rightkit-db", "0.5.13"), crate("rightkit-db", "0.4.9"),
  ]), ["below-required", "rightkit-mail-engine"]);
});

test("an app with no published path to the owner is still refused", () => {
  assert.deepEqual(database(engine), ["missing"], "no Cargo.lock");
  assert.deepEqual(database(engine, [crate("rightkit-mail-engine", "0.1.0"), crate("rightkit-db", "0.5.13")]), ["missing"], "in the lock, not reached");
  assert.deepEqual(database('[dev-dependencies]\nrightkit-mail-engine = "=0.1.0"', store("0.5.13")), ["missing"], "dev dependency");
  assert.deepEqual(database('[dependencies]\nother = "1"', [crate("other", "1.0.0", ["rightkit-db"]), crate("rightkit-db", "0.5.13")]), ["missing"], "third-party crate");
  assert.deepEqual(database(engine, [crate("rightkit-mail-engine", "0.1.0", ["rightkit-db"]), crate("rightkit-db", "0.5.13", [], null)]), ["missing"], "local copy of the owner");
});
