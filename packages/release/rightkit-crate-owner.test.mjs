// A RightKit crate published today is admitted without a new release of this tool; a stranger's rightkit-* crate never is.
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { assertSnapshotCoversLocks, prepareRightKitResolution } from "./rightkit-registry-resolver.mjs";

const SUM = "a".repeat(64);
const OURS = { login: "bogusyogi", kind: "user" };
const LONG_AGO = "2026-01-01T00:00:00Z";
// crates.io and npm, answering for one new crate and one new package neither the versions nor the ownership data name.
const registry = (users, asked = []) => async (url) => {
  asked.push(url);
  const json = (body) => ({ ok: true, status: 200, json: async () => body, text: async () => JSON.stringify(body) });
  if (url.endsWith("/rightkit-new/owners")) return users ? json({ users }) : { ok: false, status: 404 };
  if (url.startsWith("https://index.crates.io/")) return json({ name: "rightkit-new", vers: "0.1.0", cksum: SUM, yanked: false });
  if (url.endsWith("/crates/rightkit-new")) return json({ crate: { max_stable_version: "0.1.0" }, versions: [{ num: "0.1.0", created_at: LONG_AGO, yanked: false }] });
  if (url === "https://registry.npmjs.org/@rightkit%2fnew") return json({ "dist-tags": { latest: "0.1.0" }, time: { "0.1.0": LONG_AGO }, versions: { "0.1.0": { dist: { integrity: "sha512-new" } } } });
  throw new Error(`unexpected request ${url}`);
};
async function admit(users) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "rk-owner-"));
  try {
    fs.writeFileSync(path.join(root, "Cargo.toml"), '[package]\nname = "app"\nversion = "0.1.0"\n\n[dependencies]\nrightkit-new = "=0.1.0"\n');
    fs.writeFileSync(path.join(root, "Cargo.lock"), `version = 4\n\n[[package]]\nname = "app"\nversion = "0.1.0"\ndependencies = ["rightkit-new"]\n\n[[package]]\nname = "rightkit-new"\nversion = "0.1.0"\nsource = "registry+https://github.com/rust-lang/crates.io-index"\nchecksum = "${SUM}"\n`);
    fs.writeFileSync(path.join(root, "package.json"), '{ "dependencies": { "@rightkit/new": "0.1.0" } }');
    fs.writeFileSync(path.join(root, "pnpm-lock.yaml"), "lockfileVersion: '9.0'\n\nimporters:\n\n  .:\n    dependencies:\n      '@rightkit/new':\n        specifier: 0.1.0\n        version: 0.1.0\n\npackages:\n\n  '@rightkit/new@0.1.0':\n    resolution: {integrity: sha512-new}\n\nsnapshots:\n\n  '@rightkit/new@0.1.0': {}\n");
    const options = { root, versions: {}, ownership: {}, cacheDir: null, attempts: 1, warn: () => {} };
    const { snapshot } = await prepareRightKitResolution({ ...options, admission: true, fetchImpl: registry(users) });
    assertSnapshotCoversLocks(snapshot, options); // the sign half checks the admitted snapshot offline
    return snapshot.entries.map((e) => e.name).sort();
  } finally { fs.rmSync(root, { recursive: true, force: true }); }
}

test("a new crate our publisher alone owns, and a new @rightkit package, are admitted though no list names them", async () => {
  assert.deepEqual(await admit([OURS]), ["@rightkit/new", "rightkit-new"]);
});

test("a rightkit-* crate a stranger owns, shares, or that has no owner on record is refused", async () => {
  const stranger = { login: "someone", kind: "user" };
  for (const users of [[stranger], [OURS, stranger], [{ login: "bogusyogi", kind: "team" }], [], null]) {
    await assert.rejects(admit(users), /rightkit-new 0\.1\.0 .*is not a RightKit package/, JSON.stringify(users));
  }
});
