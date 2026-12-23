import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import test from "node:test";
import { assertNsisInPlaceUpgradeContract } from "./nsis-upgrade-contract.mjs";

const SHIPPED = "../node_modules/@rightkit/release/templates/nsis-in-place-upgrade.nsi";

function app(t, template) {
  const root = mkdtempSync(path.join(tmpdir(), "rk-nsis-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  mkdirSync(path.join(root, "src-tauri"));
  writeFileSync(path.join(root, "src-tauri", "tauri.conf.json"), JSON.stringify({ bundle: { windows: { nsis: { template } } } }));
  return root;
}

test("a template this package ships is accepted before node_modules exists", (t) => {
  assert.equal(assertNsisInPlaceUpgradeContract(app(t, SHIPPED)).shape, "legacy-skip-page");
});

test("an installed package without the template, and any other absent template, are refused", (t) => {
  const installed = app(t, SHIPPED);
  mkdirSync(path.join(installed, "node_modules", "@rightkit", "release"), { recursive: true });
  const unknown = app(t, "../node_modules/@rightkit/release/templates/absent.nsi");
  const own = app(t, "windows/installer.nsi");
  for (const root of [installed, unknown, own]) assert.throws(() => assertNsisInPlaceUpgradeContract(root), /missing or outside/);
});
