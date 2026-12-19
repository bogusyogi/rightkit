import { fileURLToPath } from "node:url";
import path from "node:path";
import test from "node:test";
import assert from "node:assert/strict";
import { gateTomlCheck } from "./preflight.mjs";

// HeardRight's .gate.toml at c2f7e33fb, plus the journeys block 0.6.118 told it to add: RightKit-owned steps an app hand-wrote.
const HR = `# HeardRight (.gate.toml) — minimal non-inferable exceptions for Go \`gate\` native discovery (OD-03).
env = ["SWIFT_EXEC"]

[workspace.heardright_next]
clear_tauri_bundle = true
package = [
  { cmd = "pnpm exec right-release package --config right-release.config.mjs --platform mac", systems = ["macos"] },
]
`;
const JOURNEYS = `[workspace.tauri-app-next-qa-e2e]
extra_build = [
  { systems = ["macos"], cmd = "node ../node_modules/@rightkit/release/cli/right-release.mjs journeys-build --manifest ../journeys.toml --id J-017", outputs = ["journeys/J-017"] },
]
`;
const CLEAN = `# Packaging and the journeys build are derived by the gate (no right-release step here).
env = ["SWIFT_EXEC"]
[workspace.coderight_core]
one_pass = true
`;
const at = (text) => ({ read: () => text, exists: (file) => String(file).replaceAll("\\", "/").endsWith("/.gate.toml") });

test("an app .gate.toml hand-writing RightKit's package or journeys steps is reported; app-specific keys pass", () => {
  assert.equal(gateTomlCheck("/r", at(HR)).status, "warn");
  assert.match(gateTomlCheck("/r", at(HR)).detail, /package = \[/);
  assert.match(gateTomlCheck("/r", at(JOURNEYS)).detail, /right-release|journeys-build/);
  assert.equal(gateTomlCheck("/r", at(HR), ).fix.includes("gate v0.6.7"), true);
  assert.equal(gateTomlCheck("/r", { ...at(HR), refuse: true }).status, "fail", "0.6.120 refuses");
  assert.equal(gateTomlCheck("/r", at(CLEAN)).status, "ok", "a comment that mentions right-release is prose, not a step");
  assert.equal(gateTomlCheck("/r", { read: () => "", exists: () => false }), null, "no .gate.toml, no row");
  // RightKit's own repository defines these steps and gets no row. It is the tree the package runs from; a file an app adds does not make it one.
  const own = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..");
  assert.equal(gateTomlCheck(own, { read: () => HR, exists: () => true }), null);
  assert.equal(gateTomlCheck("/r", { read: () => HR, exists: () => true }).status, "warn", "an app holding packages/release/release.mjs is still checked");
});
