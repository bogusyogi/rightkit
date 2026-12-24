import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { test } from "node:test";
import { materialAcceptanceDigest } from "../dist/index.js";
import {
  assertLegalGateContract, assertNoticeProvenance, planLegalGateContract, suiteNoticeProvenance, syncLegalGateContract,
  syncNoticeProvenance,
} from "../dist/tooling.js";

const sha = (text) => createHash("sha256").update(text).digest("hex");
const ROLES = ["license", "eula", "acceptable_use", "product_schedule", "privacy_notice", "third_party_notices"];
const document = (role) => ({
  id: role, role, title: `The ${role}`, version: "1.0", sha256: "a".repeat(64), path: `${role}.html`,
  publicUrl: `https://legal.invalid/${role}`,
  treatment: role === "privacy_notice" ? "acknowledge" : role === "third_party_notices" ? "notice" : "agree",
  material: !["privacy_notice", "third_party_notices"].includes(role),
});

function app(t) {
  const root = mkdtempSync(path.join(tmpdir(), "legal-notice-gate-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const write = (name, text) => {
    mkdirSync(path.dirname(path.join(root, name)), { recursive: true });
    writeFileSync(path.join(root, name), text);
  };
  const manifest = {
    schema: 2, suite: "right-suite-desktop", appKey: "example", productName: "Example", licensor: "Example Co",
    effectiveDate: "2026-01-01", acceptanceVersion: "example-v1", documents: ROLES.map(document),
    appendices: ["rust-licenses", "npm-licenses"].map((id) => ({ id, title: id, sha256: "b".repeat(64), path: `${id}.html` })),
  };
  write("legal/legal-manifest.json", JSON.stringify(manifest));
  return { root, write, manifest };
}

test("the suite notice rules rebind a CRLF notice, keep its line ends and then pass the check", (t) => {
  const { root, write } = app(t);
  write("package.json", JSON.stringify({ version: "2.0.0" }));
  write("pnpm-lock.yaml", "lockfileVersion: 9\n");
  write("Cargo.lock", "version = 4\n");
  write("legal/THIRD_PARTY_RUST_LICENSES.html", "rust");
  write("legal/THIRD_PARTY_NPM_LICENSES.html", "npm");
  write("legal/THIRD_PARTY_NOTICES.md", [
    "# Third-party notices",
    "**Product:** Example 1.0.0 for Windows and macOS<br>",
    "Build provenance: Example 1.0.0; old targets.<br>",
    "inputs: old.<br>",
    "generated-by=old",
    "- `THIRD_PARTY_RUST_LICENSES.html` old.",
    "- `THIRD_PARTY_NPM_LICENSES.html` old.",
    "",
  ].join("\r\n"));
  const rules = suiteNoticeProvenance({ productName: "Example", platforms: "Windows and macOS", targets: ["a", "b", "c"], cargoAbout: "0.9.9" });
  assert.throws(() => assertNoticeProvenance(rules, root), /package version drift/);
  syncNoticeProvenance(rules, root);
  const notice = readFileSync(path.join(root, "legal/THIRD_PARTY_NOTICES.md"), "utf8");
  assert.equal(notice.split("\r\n").length, 8);
  assert.doesNotMatch(notice.replaceAll("\r\n", ""), /[\r\n]/);
  assert.match(notice, /^\*\*Product:\*\* Example 2\.0\.0 for Windows and macOS<br>\r$/m);
  assert.match(notice, /supported targets `a`, `b`, and `c`\./);
  assert.ok(notice.includes(`\`Cargo.lock\` sha256=\`${sha("version = 4\n")}\``));
  assert.ok(notice.includes(`full license texts; sha256=\`${sha("rust")}\`.\r\n`));
  assertNoticeProvenance(rules, root);
});

test("the gate contract is planned from the manifest, and a missing or stale one is refused", (t) => {
  const { root, write, manifest } = app(t);
  const config = { agreementStatement: "I agree", roles: ["license", "eula"], unlistedRoles: ROLES.slice(2) };
  const expected = {
    acceptanceVersion: "example-v1",
    materialSha256: materialAcceptanceDigest(manifest),
    agreementStatement: "I agree",
    documents: ["license", "eula"].map((role) => ({ title: `The ${role}`, url: `https://legal.invalid/${role}` })),
  };
  assert.deepEqual(planLegalGateContract(config, root).contract, expected);
  assert.throws(() => assertLegalGateContract(config, root), /out of date/);
  syncLegalGateContract(config, root);
  assert.deepEqual(assertLegalGateContract(config, root), expected);
  write("src/generated/legal-contract.json", JSON.stringify({ ...expected, agreementStatement: "old" }));
  assert.throws(() => assertLegalGateContract(config, root), /out of date/);
  assert.throws(() => planLegalGateContract({ ...config, roles: ["license", "absent"] }, root), /exactly the 2 checkout-role documents/);
  const listed = ROLES.filter((role) => role !== "third_party_notices");
  assert.equal(planLegalGateContract({ agreementStatement: "I agree", roles: listed }, root).contract.documents.length, 5);
  assert.throws(() => planLegalGateContract({ agreementStatement: "I agree", roles: listed.slice(0, 4) }, root), /does not know: privacy_notice/);
});
