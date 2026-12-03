// CA-14 notice-lock-digest: a notice that records a lockfile digest is compared with a committed lock, found upward or declared in
// a legal-snapshot config's notices.hashes. notices.copies extends those hashes to named copies of the same notice (rightsites#97).
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { CONSUMER_CONTRACT_RULES } from "./consumer-contracts.mjs";

const rule = CONSUMER_CONTRACT_RULES.find((r) => r.id === "notice-lock-digest");
const sha = (text) => createHash("sha256").update(text).digest("hex");

function site(files) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "rk-ca14-"));
  for (const [rel, text] of Object.entries(files)) { fs.mkdirSync(path.dirname(path.join(root, rel)), { recursive: true }); fs.writeFileSync(path.join(root, rel), text); }
  return { root, files: Object.keys(files) };
}

const lock = "lock v1\n";
const notice = `# Notices\nGenerated from src-tauri/Cargo.lock sha256=${sha(lock)}\n`;
const config = (extra = {}) => JSON.stringify({ legalDir: "public/legal-bundle", notices: { template: "t.md", path: "THIRD_PARTY_NOTICES.md", hashes: { cargo: "legal-sources/src-tauri/Cargo.lock" }, ...extra } });

test("the notice at notices.path is proved by the declared lock copy, outside the deployed public/ tree", () => {
  const s = site({ "sites/hr/legal-snapshot.config.json": config(), "sites/hr/public/legal-bundle/THIRD_PARTY_NOTICES.md": notice, "sites/hr/legal-sources/src-tauri/Cargo.lock": lock });
  assert.deepEqual(rule.run(s), []);
});

test("a copy not named in notices.copies is unresolved; named, it is proved by the same hashes", () => {
  const files = { "sites/hr/legal-snapshot.config.json": config(), "sites/hr/public/legal-bundle/THIRD_PARTY_NOTICES.md": notice, "sites/hr/src/legal/THIRD_PARTY_NOTICES.md": notice, "sites/hr/legal-sources/src-tauri/Cargo.lock": lock };
  const unnamed = rule.run(site(files));
  assert.equal(unnamed.length, 1); assert.equal(unnamed[0].file, "sites/hr/src/legal/THIRD_PARTY_NOTICES.md"); assert.match(unnamed[0].problem, /UNSUPPORTED/);
  const named = rule.run(site({ ...files, "sites/hr/legal-snapshot.config.json": config({ copies: ["src/legal/THIRD_PARTY_NOTICES.md"] }) }));
  assert.deepEqual(named, []);
});

test("a copy whose recorded digest is not the declared lock's still fails: copies extend the lookup, never the verdict", () => {
  const stale = `# Notices\nGenerated from src-tauri/Cargo.lock sha256=${sha("lock v0\n")}\n`;
  const out = rule.run(site({ "sites/hr/legal-snapshot.config.json": config({ copies: ["src/legal/THIRD_PARTY_NOTICES.md"] }), "sites/hr/public/legal-bundle/THIRD_PARTY_NOTICES.md": notice, "sites/hr/src/legal/THIRD_PARTY_NOTICES.md": stale, "sites/hr/legal-sources/src-tauri/Cargo.lock": lock }));
  assert.equal(out.length, 1); assert.equal(out[0].subject, "sites/hr/legal-sources/src-tauri/Cargo.lock"); assert.match(out[0].problem, /generated from another lockfile/);
});
