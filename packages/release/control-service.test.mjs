import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { after, test } from "node:test";
import { CONTROL_PIN_FILE, controlServiceLockFindings, loadControlPin, ownerSessionHits, pinnedControlEntry, validateControlPin } from "./control-service.mjs";
import { parseInventory, releaseSwitchFindings, scanSwitchPaths, sourceSwitchFindings } from "./release-switch-scan.mjs";

const made = [];
after(() => { for (const dir of made) fs.rmSync(dir, { recursive: true, force: true }); });
const tmp = () => { const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-control-")); made.push(dir); return dir; };
const write = (root, rel, text) => { const file = path.join(root, rel); fs.mkdirSync(path.dirname(file), { recursive: true }); fs.writeFileSync(file, text); };

const CHECKSUM = "c".repeat(64);
const SOURCE = "registry+https://github.com/rust-lang/crates.io-index";
const PIN = { schema: 1, crate: "rightkit-control", sources: [SOURCE], minVersion: "0.4.0", versions: { "0.4.0": { checksum: CHECKSUM, protocol: 1 } }, runners: { "0.11.0": { protocol: 1 } } };
const lock = (version, extra = `source = "${SOURCE}"\nchecksum = "${CHECKSUM}"\n`) => `[[package]]\nname = "rightkit-control"\nversion = "${version}"\n${extra}`;
const INVENTORY = JSON.stringify({ schema: 1, app: "demo", switches: [] });

test("the shipped pin file is valid and pins nothing until the crate is published", () => {
  const pin = loadControlPin();
  assert.equal(pin.crate, "rightkit-control");
  assert.deepEqual(pin.versions, {});
  assert.deepEqual(validateControlPin(pin), []);
  assert.match(CONTROL_PIN_FILE, /control-service-pin\.json$/);
  assert.match(controlServiceLockFindings({ lockText: lock("0.4.0"), pin })[0].reason, /none yet/);
});

test("the pin refuses a malformed entry, a version under minVersion and a placeholder checksum", () => {
  assert.ok(validateControlPin({ ...PIN, versions: { "0.3.0": { checksum: CHECKSUM, protocol: 1 } } }).some((p) => /below minVersion/.test(p)));
  assert.ok(validateControlPin({ ...PIN, versions: { "0.4.0": { checksum: "TODO", protocol: 1 } } }).some((p) => /checksum/.test(p)));
  assert.ok(validateControlPin({ ...PIN, versions: { "0.4.0": { checksum: CHECKSUM, protocol: 0 } } }).some((p) => /protocol/.test(p)));
  assert.ok(validateControlPin({ ...PIN, crate: "rightkit-qa" }).some((p) => /crate must be/.test(p)));
});

test("the lock check admits the published crate by name, version, source and checksum, and nothing else", () => {
  assert.deepEqual(controlServiceLockFindings({ lockText: lock("0.4.0"), pin: PIN }), []);
  assert.equal(pinnedControlEntry(lock("0.4.0"), PIN).version, "0.4.0");
  for (const bad of [lock("0.3.0"), lock("0.4.1"), lock("0.4.0", `checksum = "${CHECKSUM}"\n`), lock("0.4.0", `source = "git+https://x/y"\nchecksum = "${CHECKSUM}"\n`), lock("0.4.0", `source = "${SOURCE}"\nchecksum = "${"d".repeat(64)}"\n`)]) {
    assert.equal(controlServiceLockFindings({ lockText: bad, pin: PIN })[0].rule, "control-service-unpinned");
    assert.equal(pinnedControlEntry(bad, PIN), null);
  }
  assert.deepEqual(controlServiceLockFindings({ lockText: '[[package]]\nname = "rightkit-qa"\nversion = "0.11.0"\n', pin: PIN }), []);
});

test("owner-session names are matched whole", () => {
  assert.deepEqual(ownerSessionHits('a RIGHTKIT_QA_HIDDEN b RIGHTKIT_QA_MUTE_X RIGHTKIT_QA_CONTROL_TOKEN_FILE').map((h) => h.name), ["RIGHTKIT_QA_HIDDEN", "RIGHTKIT_QA_CONTROL_TOKEN_FILE"]);
});

test("S8 source layer: an app file naming an owner-session option is refused; a file inside the crate rightkit-control is not", () => {
  const root = tmp();
  write(root, "src/main.rs", 'fn main() { let _ = std::env::var("RIGHTKIT_QA_HIDDEN"); }\n');
  write(root, "src/other.ts", 'const n = process.env.RIGHTKIT_QA_CONTROL_TOKEN_FILE;\n');
  write(root, "src/ok.rs", "fn ok() {}\n");
  const found = sourceSwitchFindings({ sourceRoot: root, inventoryText: INVENTORY }).filter((f) => f.rule === "owner-session-read-outside-owner");
  assert.deepEqual(found.map((f) => f.file.replaceAll("\\", "/")).sort(), ["src/main.rs:1", "src/other.ts:1"]);
  assert.equal(sourceSwitchFindings({ sourceRoot: root, inventoryText: INVENTORY }).some((f) => f.rule === "unregistered-read" && /RIGHTKIT_QA_/.test(f.reason)), false);
  const crate = tmp();
  write(crate, "Cargo.toml", '[package]\nname = "app"\n');
  write(crate, "vendor-less/rightkit-control/Cargo.toml", '[package]\nname = "rightkit-control"\n');
  write(crate, "vendor-less/rightkit-control/src/session.rs", 'const E: &str = "RIGHTKIT_QA_HIDDEN"; fn f() { std::env::var(E); }\n');
  assert.deepEqual(sourceSwitchFindings({ sourceRoot: crate, inventoryText: INVENTORY }).filter((f) => f.rule === "owner-session-read-outside-owner"), []);
});

test("S8 inventory: an app may not list an owner-session option", () => {
  const doc = JSON.stringify({ schema: 1, app: "demo", switches: [{ name: "RIGHTKIT_QA_HIDDEN", class: "S1", channel: "env", compiledOut: "feature:qa-native" }, { name: "X", class: "S8", channel: "env" }] });
  assert.deepEqual(parseInventory(doc).issues.map((i) => i.rule), ["owner-session-declared", "owner-session-declared"]);
});

const exe = (root, name, text) => { write(root, name, ""); fs.writeFileSync(path.join(root, name), Buffer.concat([Buffer.from([0x4d, 0x5a]), Buffer.from(text, "latin1")])); return path.join(root, name); };

test("S8 binary layer: the names are allowed only with a pinned rightkit-control in the lock; S1 to S4 names stay refused", () => {
  const root = tmp();
  const owner = exe(root, "a.exe", "xx RIGHTKIT_QA_HIDDEN xx RIGHTKIT_QA_CONTROL_TOKEN_FILE xx");
  const scanned = scanSwitchPaths([owner]);
  assert.deepEqual(scanned.findings, []);
  assert.deepEqual(scanned.ownerSession.sort(), ["RIGHTKIT_QA_CONTROL_TOKEN_FILE", "RIGHTKIT_QA_HIDDEN"]);
  const run = (lockText, binary = owner) => releaseSwitchFindings({ binaryPaths: [binary], lockText, controlPin: PIN }).findings.map((f) => f.rule);
  assert.deepEqual(run(lock("0.4.0")), []);
  assert.deepEqual(run(lock("0.3.0")), ["control-service-unpinned", "owner-session-without-pinned-control"]);
  assert.deepEqual(run('[[package]]\nname = "serde"\nversion = "1.0.0"\n'), ["owner-session-without-pinned-control"]);
  assert.deepEqual(run(undefined), ["owner-session-without-pinned-control"]);
  const plain = exe(root, "b.exe", "nothing here");
  assert.deepEqual(run(undefined, plain), []);
  const denied = exe(root, "c.exe", "RIGHTKIT_QA_NATIVE RIGHTKIT_QA_DATA_DIR RIGHTKIT_CONTROL_SERVICE");
  assert.deepEqual(run(lock("0.4.0"), denied), ["release-switch-names", "release-switch-names", "release-switch-names"]);
});

test("the old embedded control server marker stays refused with the new crate in the lock", async () => {
  const { assertNoQaControl } = await import("./qa-control-scan.mjs");
  const root = tmp();
  const marked = exe(root, "old.exe", "RIGHTKIT-QA-CONTROL-SERVER-PRESENT");
  assert.throws(() => assertNoQaControl([marked], "release"), /old rightkit-qa embedded control server/);
  const clean = exe(root, "new.exe", "RIGHTKIT_QA_HIDDEN RIGHTKIT_QA_CONTROL_TOKEN_FILE");
  assert.doesNotThrow(() => assertNoQaControl([clean], "release"));
});
