import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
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

const npmLock = ({ importer, packages }) => {
  const entries = Object.entries(packages);
  const deps = (table) => Object.entries(table).map(([name, ref]) => `      '${name}': ${ref}\n`).join("");
  return `lockfileVersion: '9.0'\n\nimporters:\n\n  .:\n${Object.entries(importer).map(([section, table]) => `    ${section}:\n${Object.entries(table).map(([name, version]) => `      '${name}':\n        specifier: ${version}\n        version: ${version}\n`).join("")}`).join("")}\npackages:\n\n${entries.map(([id, { resolution = "{integrity: sha512-AA==}" }]) => `  '${id}':\n    resolution: ${resolution}\n\n`).join("")}snapshots:\n\n${entries.map(([id, { dependencies }]) => (dependencies ? `  '${id}':\n    dependencies:\n${deps(dependencies)}\n` : `  '${id}': {}\n\n`)).join("")}`;
};
const logs = ({ manifest, packages, lock = true, git = null, asked = "@rightkit/logs" }) => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "rk-mandatory-"));
  const run = (...args) => execFileSync("git", ["-C", root, "-c", "user.name=t", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false", "-c", "core.hooksPath=/dev/null", ...args], { stdio: "ignore" });
  try {
    fs.writeFileSync(path.join(root, "package.json"), JSON.stringify({ name: "demo", ...manifest }));
    if (git) { run("init", "-q"); run("add", "package.json"); }
    if (lock) fs.writeFileSync(path.join(root, "pnpm-lock.yaml"), npmLock({ importer: manifest, packages }));
    if (git === "committed") run("add", "pnpm-lock.yaml");
    if (git) run("commit", "-q", "-m", "demo");
    const { status, carriedBy } = checkApp(root, { profile: "desktop" }).owners.find((owner) => owner.owner === asked);
    return carriedBy ? [status, carriedBy] : [status];
  } finally { fs.rmSync(root, { recursive: true, force: true }); }
};
const workspace = { dependencies: { "@rightkit/document-workspace": "0.3.1" } };
const documents = (version, owner = {}) => ({
  "@rightkit/document-workspace@0.3.1": { dependencies: { "@rightkit/document-core": "0.3.1" } },
  "@rightkit/document-core@0.3.1": { dependencies: { "@rightkit/logs": version } },
  [`@rightkit/logs@${version}`]: owner,
});

test("an owner the committed pnpm-lock.yaml reaches through a published @rightkit package counts as adopted", () => {
  assert.deepEqual(logs({ manifest: workspace, packages: documents("0.1.9") }), ["ok", "@rightkit/document-workspace"], "exported tree");
  assert.deepEqual(logs({ manifest: workspace, packages: documents("0.1.9"), git: "committed" }), ["ok", "@rightkit/document-workspace"], "checkout");
});

test("an npm owner below its minimum version is refused on the locked version", () => {
  assert.deepEqual(logs({ manifest: workspace, packages: documents("0.0.1") }), ["below-required", "@rightkit/document-workspace"]);
});

test("OW-05: tauri-shell reached through a published @rightkit package stands in for @rightkit/tauri, below its own minimum it does not", () => {
  const judged = (version) => logs({ asked: "@rightkit/tauri", manifest: { dependencies: { "@rightkit/document-core": "0.3.1" } }, packages: {
    "@rightkit/document-core@0.3.1": { dependencies: { "@rightkit/tauri-shell": version } }, [`@rightkit/tauri-shell@${version}`]: {} } });
  assert.deepEqual(judged("0.1.4"), ["ok"]);
  assert.deepEqual(judged("0.1.0"), ["missing"]);
});
test("an app with no published npm path to the owner is still refused", () => {
  const packages = documents("0.1.9");
  assert.deepEqual(logs({ manifest: workspace, packages, lock: false }), ["missing"], "no lock");
  assert.deepEqual(logs({ manifest: workspace, packages, git: "untracked" }), ["missing"], "lock not committed");
  assert.deepEqual(logs({ manifest: { devDependencies: workspace.dependencies }, packages }), ["missing"], "dev dependency");
  assert.deepEqual(logs({ manifest: { ...workspace, devDependencies: { "@rightkit/logs": "0.1.9" } }, packages }), ["missing"], "owner listed for development only");
  assert.deepEqual(logs({ manifest: { dependencies: { other: "1.0.0" } }, packages: { "other@1.0.0": { dependencies: { "@rightkit/logs": "0.1.9" } }, "@rightkit/logs@0.1.9": {} } }), ["missing"], "third-party package");
  assert.deepEqual(logs({ manifest: { dependencies: { "@rightkit/document-workspace": "0.3.1" } }, packages: { "@rightkit/document-workspace@0.3.1": {}, "@rightkit/logs@0.1.9": {} } }), ["missing"], "in the lock, not reached");
  assert.deepEqual(logs({ manifest: workspace, packages: documents("0.1.9", { resolution: "{directory: ../logs, type: directory}" }) }), ["missing"], "local copy of the owner");
});

// The header says min and registryMax are the same recorded version, so a raise of one alone is refused here (rk#2111).
test("every registryMax in the mandatory set equals its min", () => {
  const data = JSON.parse(fs.readFileSync(new URL("./ownership-mandatory-set.json", import.meta.url), "utf8"));
  const entries = [];
  const walk = (value) => {
    if (value === null || typeof value !== "object") return;
    if (Object.hasOwn(value, "registryMax")) entries.push(value);
    Object.values(value).forEach(walk);
  };
  walk(data);
  assert.ok(entries.length > 0);
  assert.deepEqual(entries.filter((entry) => entry.min !== entry.registryMax), []);
});
