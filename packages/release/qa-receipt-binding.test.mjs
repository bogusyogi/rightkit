import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { QA_RECEIPT_RETIRED, qaReceiptFromSealed, qaReceiptProblem, sealedQaReceiptProblem } from "./step1c.mjs";
import { admitInstalledQa, installedQaRecordPath, reportInstalledQa, sealedL18Problem } from "./release-qa-audit.mjs";
import { qaReceiptPath, readQaReceipt } from "./release-qa-receipt.mjs";
import { gateOpts, gitFixture, manifestOf, policyWith, releaseIdOf, SHA, writeHardenedReceipt } from "./release-qa-fixtures.mjs";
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

test("L18: sealedL18Problem derives from the receipt admitInstalledQa verified and skips mobile", () => {
  const fx = gitFixture();
  try {
    const releaseId = releaseIdOf(fx);
    const manifest = manifestOf(fx, releaseId);
    assert.match(sealedL18Problem({ verifiedReceipt: null, platform: "mac", sealedPackageSha256: [SHA("a")] }), /no sealed installed QA receipt/);
    writeHardenedReceipt(fx, { releaseId });
    const admitted = admitInstalledQa(gateOpts(fx, releaseId, "mac", { manifest }), { policy: policyWith(), pid: 1111, provider: "github-releases" });
    assert.equal(sealedL18Problem({ verifiedReceipt: admitted.verifiedReceipt, platform: "mac", sealedPackageSha256: [SHA("a")] }), null);
    assert.match(sealedL18Problem({ verifiedReceipt: admitted.verifiedReceipt, platform: "mac", sealedPackageSha256: [SHA("9")] }), /not the sealed package/);
    assert.equal(sealedL18Problem({ verifiedReceipt: null, platform: "android", sealedPackageSha256: [SHA("9")] }), null);
  } finally { fs.rmSync(fx, { recursive: true, force: true }); }
});

test("L18: a receipt file swapped after admission does not change what L18 evaluates", () => {
  const fx = gitFixture();
  try {
    const releaseId = releaseIdOf(fx);
    const manifest = manifestOf(fx, releaseId);
    const { receipt: signed } = writeHardenedReceipt(fx, { releaseId });
    const admitted = admitInstalledQa(gateOpts(fx, releaseId, "mac", { manifest }), { policy: policyWith(), pid: 1111, provider: "github-releases" });
    assert.equal(admitted.status, "passed");
    assert.equal(admitted.receiptDigest, signed.digest);
    assert.equal("verifiedReceipt" in JSON.parse(fs.readFileSync(installedQaRecordPath({ repoRoot: fx, releaseId, platform: "mac" }), "utf8")), false, "the verified receipt is not written to qa-installed.json");
    // Swap the on-disk receipt for an unsigned one that carries the sealed digest and a failed status.
    const forged = { ...JSON.parse(JSON.stringify(signed)), status: "failed", signature: undefined };
    fs.writeFileSync(qaReceiptPath({ repoRoot: fx, releaseId, platform: "mac", stage: "installed" }), `${JSON.stringify(forged, null, 2)}\n`);
    assert.equal(sealedQaReceiptProblem(readQaReceipt(qaReceiptPath({ repoRoot: fx, releaseId, platform: "mac", stage: "installed" }))) !== null, true, "the disk copy is now refused");
    assert.equal(sealedL18Problem({ verifiedReceipt: admitted.verifiedReceipt, platform: "mac", sealedPackageSha256: [SHA("a")] }), null, "L18 uses the verified object, not the swapped file");
  } finally { fs.rmSync(fx, { recursive: true, force: true }); }
});

test("L18: upload-release, publish-update and github-release refuse --qa-receipt and report the sealed receipt without deciding on it", () => {
  for (const file of ["upload-release.mjs", "publish-update.mjs", "github-release.mjs"]) {
    const src = fs.readFileSync(new URL(`./${file}`, import.meta.url), "utf8");
    assert.match(src, /--qa-receipt.*QA_RECEIPT_RETIRED/, `${file} refuses --qa-receipt`);
    assert.match(src, /^ *reportInstalledQa\(\{[^}]*sealedPackageSha256: sealedDigests \}/m, `${file} reports on the sealed digests`);
    assert.doesNotMatch(src, /admitInstalledQa|sealedL18Problem/, `${file} takes no refusal from QA`);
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

test("publication goes on without a passing QA receipt and says so", () => {
  const fx = gitFixture();
  try {
    const releaseId = releaseIdOf(fx);
    const manifest = manifestOf(fx, releaseId);
    const lines = [];
    const report = (digests) => reportInstalledQa({ ...gateOpts(fx, releaseId, "mac", { manifest }), sealedPackageSha256: digests }, { policy: policyWith(), pid: 1111, provider: "r2", log: (line) => lines.push(line) });
    assert.match(report([SHA("a")]).problem, /no installed QA receipt/);
    writeHardenedReceipt(fx, { platform: "mac", releaseId });
    assert.deepEqual(report([SHA("a")]), { passed: true, problem: null });
    const record = installedQaRecordPath({ repoRoot: fx, releaseId, platform: "mac" });
    assert.equal(fs.existsSync(record), true);
    assert.match(report([SHA("9")]).problem, /not the sealed package/);
    assert.equal(fs.existsSync(record), false, "a passed record does not outlive a receipt that no longer passes");
    assert.equal(lines.length, 3);
    for (const line of lines) assert.match(line, /publication does not depend on it$/);
  } finally { fs.rmSync(fx, { recursive: true, force: true }); }
});
