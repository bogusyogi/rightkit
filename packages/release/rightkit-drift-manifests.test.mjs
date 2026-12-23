import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";
import { applyRightkitAdoption, cargoPins, rightkitDrift } from "./rightkit-drift.mjs";

const versions = { cargo: { "rightkit-memory": "2.0.0", "rightkit-memory-core": "1.0.0", "rightkit-x": "1.0.1", "rightkit-y": "0.3.0" } };

function appWith(cargoToml) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-drift-"));
  fs.writeFileSync(path.join(dir, "Cargo.toml"), cargoToml);
  return dir;
}

test("a renamed dependency is read by its package, not its alias", () => {
  const dir = appWith('[dependencies]\nrightkit-memory = { package = "rightkit-memory-core", version = "1.0.0" }\n');
  assert.deepEqual(rightkitDrift(dir, versions), []);
  assert.deepEqual(cargoPins('[dependencies]\nmemory = { package = "rightkit-memory-core", version = "=0.9.0" }\n').map((p) => [p.name, p.current]), [["rightkit-memory-core", "0.9.0"]]);
});

test("a dependency written as its own table is found, and its version line is the one written", () => {
  const cargoToml = '[dependencies.rightkit-x]\nversion = "1.0.0"\nfeatures = ["a"]\n';
  const dir = appWith(cargoToml);
  assert.deepEqual(rightkitDrift(dir, versions).map((d) => [d.name, d.current, d.latest]), [["rightkit-x", "1.0.0", "1.0.1"]]);
  applyRightkitAdoption(dir, versions, { refreshLocks: false });
  assert.equal(fs.readFileSync(path.join(dir, "Cargo.toml"), "utf8"), '[dependencies.rightkit-x]\nversion = "1.0.1"\nfeatures = ["a"]\n');
});

test("an own table with a package rename is named by the package", () => {
  const dir = appWith('[dependencies."memory"]\npackage = "rightkit-memory-core"\nversion = "1.0.0"\n');
  assert.deepEqual(rightkitDrift(dir, { cargo: { "rightkit-memory-core": "1.0.1" } }).map((d) => d.name), ["rightkit-memory-core"]);
});

test("target-specific and dev/build tables are scanned", () => {
  const cargoToml = [
    "[target.'cfg(unix)'.dependencies]",
    'rightkit-x = "1.0.0"',
    "[target.x86_64-pc-windows-msvc.dev-dependencies.rightkit-y]",
    'version = "0.2.0"',
    "[build-dependencies]",
    'rightkit-y = { version = "0.2.0" }',
    "",
  ].join("\n");
  const found = cargoPins(cargoToml).map((p) => [p.name, p.current, p.index]);
  assert.deepEqual(found, [["rightkit-x", "1.0.0", 1], ["rightkit-y", "0.2.0", 3], ["rightkit-y", "0.2.0", 5]]);
});

test("workspace dependencies: a pinned version is found, path and workspace-inherited entries are not pins", () => {
  const cargoToml = [
    "[workspace.dependencies]",
    'rightkit-x = "=1.0.0"',
    'rightkit-y = { version = "0.2.0", path = "crates/y" }',
    "[dependencies]",
    "rightkit-x = { workspace = true }",
    "",
  ].join("\n");
  assert.deepEqual(cargoPins(cargoToml).map((p) => [p.name, p.current]), [["rightkit-x", "1.0.0"]]);
});

test("writing keeps a renamed alias and its neighbours on their own lines", () => {
  const cargoToml = [
    "[dependencies]",
    'rightkit-memory = { package = "rightkit-memory-core", version = "1.0.0" }',
    'rightkit-x = "1.0.0"',
    "",
  ].join("\n");
  const dir = appWith(cargoToml);
  applyRightkitAdoption(dir, { cargo: { "rightkit-memory-core": "1.0.0", "rightkit-x": "1.0.1" } }, { refreshLocks: false });
  assert.equal(
    fs.readFileSync(path.join(dir, "Cargo.toml"), "utf8"),
    ['[dependencies]', 'rightkit-memory = { package = "rightkit-memory-core", version = "1.0.0" }', 'rightkit-x = "1.0.1"', ""].join("\n"),
  );
});

test("a manifest with Windows line ends is read, and written back with them", () => {
  const cargoToml = '[dependencies]\r\nrightkit-x = "1.0.0"\r\nserde = "1.0.0"\r\n';
  const dir = appWith(cargoToml);
  assert.deepEqual(rightkitDrift(dir, versions).map((d) => d.name), ["rightkit-x"]);
  applyRightkitAdoption(dir, versions, { refreshLocks: false });
  assert.equal(fs.readFileSync(path.join(dir, "Cargo.toml"), "utf8"), cargoToml.replace('rightkit-x = "1.0.0"', 'rightkit-x = "1.0.1"'));
});

test("with Windows line ends, a commented header still ends the table before it", () => {
  const cargoToml = '[dependencies.rightkit-x]\r\nversion = "1.0.0"\r\n[dependencies.serde] # json\r\nversion = "1.0.0"\r\n';
  assert.deepEqual(cargoPins(cargoToml).map((p) => [p.name, p.index]), [["rightkit-x", 1]]);
});

test("an array table such as [[bin]] ends the dependency before it", () => {
  const cargoToml = '[dependencies.rightkit-x]\nversion = "1.0.0"\n\n[[bin]]\nname = "tool"\npath = "src/tool.rs"\n';
  assert.deepEqual(cargoPins(cargoToml).map((p) => [p.name, p.index]), [["rightkit-x", 1]]);
});

test("a comment neither hides a pin nor renames it", () => {
  const cargoToml = [
    "[dependencies]",
    'rightkit-x = { version = "1.0.0" } # was path = "../x"',
    'serde = { version = "1.0.0" } # package = "rightkit-y"',
    'rightkit-y = { version = "0.2.0", features = ["a#b"] }',
    "",
  ].join("\n");
  assert.deepEqual(cargoPins(cargoToml).map((p) => [p.name, p.index]), [["rightkit-x", 1], ["rightkit-y", 3]]);
});
