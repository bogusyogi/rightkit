import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { QA_RECEIPT_RETIRED, qaReceiptFromSealed, qaReceiptProblem, sealedQaReceiptProblem } from "./step1c.mjs";
import { sealedL18Problem } from "./release-qa-audit.mjs";
import { gitFixture, manifestOf, releaseIdOf, SHA, writeHardenedReceipt } from "./release-qa-fixtures.mjs";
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

test("L18: the values derive from the verified sealed installed receipt and bind to the sealed package", () => {
  const sealed = (over = {}) => ({
    status: "passed", platform: "mac", artifacts: [{ name: "demo.dmg", sha256: sha("a"), sizeBytes: 3 }],
    journeys: { receiptSha256: sha("b"), runId: "run-1", hostOs: "macos", startedAt: "2026-10-09T00:00:00Z", endedAt: "2026-10-09T00:01:00Z" },
    evidence: { runId: "e1" }, execution: { startedAt: "x", finishedAt: "y" }, ...over,
  });
  assert.deepEqual(qaReceiptFromSealed(sealed()), { packageSha256: [sha("a")], journeyListSha256: sha("b"), session: { runId: "run-1", hostOs: "macos", startedAt: "2026-10-09T00:00:00Z", endedAt: "2026-10-09T00:01:00Z" } });
  assert.equal(sealedQaReceiptProblem(sealed(), { sealedPackageSha256: [sha("c"), sha("a")] }), null);
  assert.match(sealedQaReceiptProblem(sealed(), { sealedPackageSha256: [sha("c")] }), /L18: .*not the sealed package/);
  assert.match(sealedQaReceiptProblem(sealed(), { sealedPackageSha256: [] }), /sealed package digest is unknown/);
  assert.match(sealedQaReceiptProblem(null), /L18: no sealed installed QA receipt/);
  assert.match(sealedQaReceiptProblem(sealed({ status: "failed" })), /is failed, not passed/);
  assert.match(sealedQaReceiptProblem(sealed({ journeys: null })), /journey-list SHA-256 missing/);
  assert.match(sealedQaReceiptProblem(sealed({ journeys: { receiptSha256: sha("b") }, execution: {} })), /session record missing/);
  assert.match(sealedQaReceiptProblem(sealed({ artifacts: [] })), /package SHA-256 missing/);
});

test("L18: sealedL18Problem reads the sealed receipt written by `right-release qa` and skips mobile", () => {
  const fx = gitFixture();
  try {
    const releaseId = releaseIdOf(fx);
    assert.match(sealedL18Problem({ repoRoot: fx, manifest: manifestOf(fx, releaseId), platform: "mac", sealedPackageSha256: [SHA("a")] }), /no sealed installed QA receipt/);
    writeHardenedReceipt(fx, { releaseId });
    assert.equal(sealedL18Problem({ repoRoot: fx, manifest: manifestOf(fx, releaseId), platform: "mac", sealedPackageSha256: [SHA("a")] }), null);
    assert.match(sealedL18Problem({ repoRoot: fx, manifest: manifestOf(fx, releaseId), platform: "mac", sealedPackageSha256: [SHA("9")] }), /not the sealed package/);
    assert.equal(sealedL18Problem({ repoRoot: fx, manifest: manifestOf(fx, releaseId), platform: "android", sealedPackageSha256: [SHA("9")] }), null);
  } finally { fs.rmSync(fx, { recursive: true, force: true }); }
});

test("L18: upload-release, publish-update and github-release refuse --qa-receipt and read the sealed receipt after the policy-mode admission", () => {
  for (const file of ["upload-release.mjs", "publish-update.mjs", "github-release.mjs"]) {
    const src = fs.readFileSync(new URL(`./${file}`, import.meta.url), "utf8");
    assert.match(src, /--qa-receipt.*QA_RECEIPT_RETIRED/, `${file} refuses --qa-receipt`);
    assert.match(src, /sealedL18Problem\(\{[^}]*sealedPackageSha256: sealedDigests \}\)/, `${file} binds the sealed receipt to the sealed digests`);
    assert.ok(src.indexOf("admitInstalledQa({") < src.indexOf("sealedL18Problem({"), `${file} derives L18 from the receipt admitInstalledQa verified`);
    assert.doesNotMatch(src, /qaReceiptFileProblem/, `${file} no longer reads an unsealed receipt file`);
  }
  assert.equal(QA_RECEIPT_RETIRED, "--qa-receipt is retired: L18 reads the sealed installed receipt");
});

test("GC-A30: commit-citations, version-already-sealed, sign-receipt-in-snapshot and notice-lock-digest run in the compile tier", () => {
  for (const id of ["commit-citations", "version-already-sealed", "sign-receipt-in-snapshot", "notice-lock-digest"]) {
    assert.ok(RULES.some((rule) => rule.id === id), `${id} is a registered rule`);
    assert.ok(COMPILE_TIER_IDS.has(id), `${id} is compile tier`);
    assert.equal(tierOf(RULES.find((rule) => rule.id === id)), "compile");
  }
});
