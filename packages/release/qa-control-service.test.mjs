import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { test } from "node:test";
import { cargoManifestIssues } from "./qa-build-features.mjs";
import { QA_CONTROL_MARKER, QA_RULES, RuleScanner, bufferQaFindings } from "./qa-control-scan.mjs";
import { bufferSwitchFindings } from "./release-switch-scan.mjs";
import { RENAMED_AWAY } from "./renamed-away.mjs";

// orthic#35 item 5: the leak scans keep refusing the old QA-only server and qa-native, and do not refuse the
// rightkit-control service that ADR-0005 revision 6 ships in every app.

const ELF = Buffer.from([0x7f, 0x45, 0x4c, 0x46]);
const binary = (...strings) => Buffer.concat([ELF, Buffer.alloc(60), ...strings.map((s) => Buffer.from(`\0${s}\0`, "latin1"))]);
// Strings the rightkit-control service puts in a binary: its crate name, its owner-pass file variable, its doors.
const CONTROL_SERVICE = ["rightkit-control", "rightkit_control::service", "RIGHTKIT_QA_CONTROL_TOKEN_FILE", "owner door", "public door"];

test("a binary with the rightkit-control service passes the QA scan and the switch-name scan", () => {
  const bytes = binary(...CONTROL_SERVICE);
  assert.deepEqual(bufferQaFindings(bytes), []);
  const scanner = new RuleScanner(); scanner.push(bytes);
  assert.deepEqual(scanner.findings(), []);
  assert.deepEqual(bufferSwitchFindings(bytes), []);
});

test("the old embedded QA server is still refused, with or without the service beside it", () => {
  const bytes = binary(...CONTROL_SERVICE, QA_CONTROL_MARKER);
  assert.deepEqual(bufferQaFindings(bytes).map((f) => f.rule), ["qa-control-server"]);
  // Its launch selector is still a forbidden switch name.
  assert.ok(bufferSwitchFindings(binary("RIGHTKIT_CONTROL_SERVICE")).some((f) => f.reason.includes("RIGHTKIT_CONTROL_SERVICE")));
  assert.ok(bufferSwitchFindings(binary("RIGHTKIT_QA_NATIVE")).some((f) => f.reason.includes("RIGHTKIT_QA_NATIVE")));
});

test("a manifest that depends on the rightkit-control service is clean; qa-native and the old servers are refused", () => {
  const service = `[package]\nname = "app"\nversion = "0.1.0"\n\n[dependencies]\nrightkit-control = { version = "0.6.3", features = ["service"] }\n`;
  assert.deepEqual(cargoManifestIssues(service), []);
  const qaNative = `${service}\n[features]\ndefault = ["qa-native"]\nqa-native = []\n`;
  assert.ok(cargoManifestIssues(qaNative).some((issue) => issue.includes("qa-native")));
  const embedded = `[package]\nname = "app"\nversion = "0.1.0"\n\n[dependencies]\nrightkit-qa = { version = "0.6", features = ["control"] }\n`;
  assert.ok(cargoManifestIssues(embedded).some((issue) => issue.includes("rightkit-qa")));
  const driver = `[package]\nname = "app"\nversion = "0.1.0"\n\n[dependencies]\nrightkit-qa-driver = { version = "0.3", features = ["qa-control"] }\n`;
  assert.ok(cargoManifestIssues(driver).some((issue) => issue.includes("qa-control")));
  // The old driver under its first name, with its QA feature, is refused too.
  const oldName = `[package]\nname = "app"\nversion = "0.1.0"\n\n[dependencies]\nrightkit-control = { version = "0.1", features = ["qa-control"] }\n`;
  assert.ok(cargoManifestIssues(oldName).some((issue) => issue.includes("qa-control")));
});

test("rightkit-control is a live crate, not a renamed-away one", () => {
  assert.equal(RENAMED_AWAY.has("rightkit-control"), false);
  assert.equal(RENAMED_AWAY.has("rightkit-shell"), true);
});

// ViewRight on Windows, 23 December 2026: the shell spelled a name its own release scan refuses, found only after a full compile.
test("the shell every app links does not spell a debugging name that the binary scan refuses", () => {
  const src = new URL("../../crates/rightkit-tauri-shell/src/", import.meta.url);
  const names = QA_RULES.find((rule) => rule.id === "remote-debugging").signatures.map((signature) => signature.text);
  const spelled = readdirSync(src, { recursive: true }).filter((file) => file.endsWith(".rs")).flatMap((file) =>
    readFileSync(new URL(file.replaceAll("\\", "/"), src), "utf8").split("\n").flatMap((line, n) =>
      !line.trim().startsWith("//") && names.some((name) => line.includes(name)) ? [`${file}:${n + 1}`] : []));
  assert.deepEqual(spelled, []);
});
