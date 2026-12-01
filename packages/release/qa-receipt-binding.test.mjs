import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { qaReceiptFileProblem, qaReceiptProblem } from "./step1c.mjs";
import { COMPILE_TIER_IDS, RULES, tierOf } from "./app-check.mjs";

const sha = (c) => c.repeat(64);
const receipt = (over = {}) => ({ packageSha256: sha("a"), journeyListSha256: sha("b"), session: { id: "s1" }, ...over });

test("L18: a receipt binds to the actual sealed package digest", () => {
  assert.equal(qaReceiptProblem(receipt()), null);
  assert.equal(qaReceiptProblem(receipt(), { sealedPackageSha256: sha("a") }), null);
  assert.equal(qaReceiptProblem(receipt(), { sealedPackageSha256: [sha("c"), sha("a")] }), null);
  assert.match(qaReceiptProblem(receipt(), { sealedPackageSha256: sha("c") }), /L18: .*not the sealed package/);
  assert.match(qaReceiptProblem(receipt(), { sealedPackageSha256: [] }), /L18: the sealed package digest is unknown/);
});

test("L18: qaReceiptFileProblem refuses a missing, unreadable, invalid or unbound receipt file", () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-qa-receipt-"));
  try {
    assert.match(qaReceiptFileProblem(""), /L18: no QA receipt/);
    assert.match(qaReceiptFileProblem(path.join(dir, "absent.json")), /L18: .*unreadable/);
    const bad = path.join(dir, "bad.json");
    fs.writeFileSync(bad, "{ not json");
    assert.match(qaReceiptFileProblem(bad), /L18: .*unreadable or not JSON/);
    const good = path.join(dir, "good.json");
    fs.writeFileSync(good, JSON.stringify(receipt()));
    assert.equal(qaReceiptFileProblem(good, { sealedPackageSha256: [sha("a")] }), null);
    assert.match(qaReceiptFileProblem(good, { sealedPackageSha256: [sha("d")] }), /not the sealed package/);
    const noSession = path.join(dir, "no-session.json");
    fs.writeFileSync(noSession, JSON.stringify(receipt({ session: null })));
    assert.match(qaReceiptFileProblem(noSession), /session record missing/);
  } finally { fs.rmSync(dir, { recursive: true, force: true }); }
});

test("L18: upload-release, publish-update and github-release refuse a missing or unbound QA receipt before they publish", () => {
  for (const file of ["upload-release.mjs", "publish-update.mjs", "github-release.mjs"]) {
    const src = fs.readFileSync(new URL(`./${file}`, import.meta.url), "utf8");
    assert.match(src, /"--qa-receipt"/, `${file} parses --qa-receipt`);
    assert.match(src, /qaReceiptFileProblem\(qaReceipt, \{ sealedPackageSha256: sealedDigests \}\)/, `${file} binds the receipt to the sealed digests`);
    assert.ok(src.indexOf("qaReceiptFileProblem(qaReceipt") < src.indexOf("admitInstalledQa({"), `${file} refuses before the policy-mode admission`);
  }
});

test("GC-A30: commit-citations, version-already-sealed, sign-receipt-in-snapshot and notice-lock-digest run in the compile tier", () => {
  for (const id of ["commit-citations", "version-already-sealed", "sign-receipt-in-snapshot", "notice-lock-digest"]) {
    assert.ok(RULES.some((rule) => rule.id === id), `${id} is a registered rule`);
    assert.ok(COMPILE_TIER_IDS.has(id), `${id} is compile tier`);
    assert.equal(tierOf(RULES.find((rule) => rule.id === id)), "compile");
  }
});
