import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { materialAcceptanceDigest } from "../dist/index.js";

const bin = path.join(path.dirname(fileURLToPath(import.meta.url)), "..", "bin", "rightkit-legal.mjs");
const run = (root, ...args) => spawnSync(process.execPath, [bin, "contract", "--root", root, ...args], { encoding: "utf8" });


const document = (role, treatment, material = false) => ({
  id: role, role, title: role, version: "1.0", sha256: "a".repeat(64), path: `${role}.html`,
  publicUrl: `https://legal.invalid/${role}`, treatment, material,
});
const fixture = () => ({
  schema: 2, suite: "right-suite-desktop", appKey: "example", productName: "Example", licensor: "Example Co",
  effectiveDate: "2026-01-01", acceptanceVersion: "example-v1",
  documents: [
    ...["license", "eula", "acceptable_use", "product_schedule"].map((role) => document(role, "agree", true)),
    document("privacy_notice", "acknowledge"),
    document("third_party_notices", "notice"),
  ],
});

function app(t, edit = (manifest) => manifest) {
  const root = mkdtempSync(path.join(tmpdir(), "legal-contract-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  mkdirSync(path.join(root, "legal"));
  const manifest = edit(fixture());
  writeFileSync(path.join(root, "legal/legal-manifest.json"), JSON.stringify(manifest));
  return { root, manifest, contract: path.join(root, "src/generated/legal-contract.json") };
}

test("writes the version and the material digest, and --check then passes", (t) => {
  const { root, manifest, contract } = app(t);
  assert.equal(run(root).status, 0);
  assert.deepEqual(JSON.parse(readFileSync(contract, "utf8")), {
    acceptanceVersion: manifest.acceptanceVersion,
    materialSha256: materialAcceptanceDigest(manifest),
  });
  assert.equal(run(root, "--check").status, 0);
});

test("--check refuses a missing or stale contract and leaves it alone", (t) => {
  const { root, contract } = app(t);
  assert.equal(run(root, "--check").status, 1);
  mkdirSync(path.dirname(contract), { recursive: true });
  writeFileSync(contract, "{}\n");
  const stale = run(root, "--check");
  assert.equal(stale.status, 1);
  assert.match(stale.stderr, /out of date/);
  assert.equal(readFileSync(contract, "utf8"), "{}\n");
});

test("refuses an invalid manifest and an output outside the app", (t) => {
  const broken = app(t, (manifest) => ({ ...manifest, acceptanceVersion: " " }));
  assert.equal(run(broken.root).status, 1);
  assert.equal(run(app(t).root, "--output", "../outside.json").status, 1);
});
