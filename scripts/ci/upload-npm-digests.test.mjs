// publish-direct 49485691619 published @rightkit/release 0.6.103 and then refused it as "different bytes": the gate
// packer seals sha256 only, and the readback compared npm's shasum with an undefined sealed sha1 (rightkit#2386).
import { test } from "node:test";
import assert from "node:assert/strict";
import crypto from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { npmDigests, reconcileUnit, waitForNpmBytes } from "./upload.mjs";

const digest = (alg, bytes, enc = "hex") => crypto.createHash(alg).update(bytes).digest(enc);

function sealed() {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-npm-digests-"));
  const bytes = crypto.randomBytes(4096);
  fs.writeFileSync(path.join(dir, "rightkit-release.tgz"), bytes);
  // The shape of the real gate manifest: name, version, dir, file, sha256, size. No sha1, no integrity.
  const unit = { name: "@rightkit/release", version: "0.6.103", dir: "packages/release", file: "rightkit-release.tgz", sha256: digest("sha256", bytes), size: bytes.length };
  return { dir, bytes, unit, served: { shasum: digest("sha1", bytes), integrity: `sha512-${digest("sha512", bytes, "base64")}` } };
}
const registry = (dist) => async () => new Response(JSON.stringify({ dist }), { status: 200 });

test("a gate unit sealed with sha256 only is read back as the same bytes npm serves", async () => {
  const { dir, unit, served } = sealed();
  const full = { ...unit, ...npmDigests(dir, unit) };
  assert.equal(full.sha1, served.shasum);
  assert.equal(full.integrity, served.integrity);
  await waitForNpmBytes({ name: unit.name, version: unit.version, sha1: full.sha1, integrity: full.integrity, fetchImpl: registry(served), attempts: 1, pause: 0 });
  assert.equal(await reconcileUnit({ registry: "npm", unit: full, fetchImpl: registry(served) }), "same");
});

test("other bytes on npm are still refused", async () => {
  const { dir, unit } = sealed();
  const full = { ...unit, ...npmDigests(dir, unit) };
  const other = crypto.randomBytes(16);
  const dist = { shasum: digest("sha1", other), integrity: `sha512-${digest("sha512", other, "base64")}` };
  await assert.rejects(waitForNpmBytes({ name: unit.name, version: unit.version, sha1: full.sha1, integrity: full.integrity, fetchImpl: registry(dist), attempts: 1, pause: 0 }), /serves different bytes/);
  await assert.rejects(reconcileUnit({ registry: "npm", unit: full, fetchImpl: registry(dist) }), /already serves different bytes/);
});

test("the readback refuses to compare when no sealed digests were given", async () => {
  const { unit, served } = sealed();
  await assert.rejects(waitForNpmBytes({ name: unit.name, version: unit.version, sha1: undefined, integrity: undefined, fetchImpl: registry(served), attempts: 1, pause: 0 }), /no sealed sha1\/integrity/);
  await assert.rejects(reconcileUnit({ registry: "npm", unit, fetchImpl: registry(served) }), /no sealed sha1\/integrity/);
});

test("a sealed file that changed, or a sealed digest that disagrees with it, is refused", () => {
  const { dir, unit } = sealed();
  assert.throws(() => npmDigests(dir, { ...unit, sha1: "0".repeat(40) }), /sealed sha1/);
  fs.appendFileSync(path.join(dir, unit.file), "x");
  assert.throws(() => npmDigests(dir, unit), /no longer matches its sealed sha256/);
});
