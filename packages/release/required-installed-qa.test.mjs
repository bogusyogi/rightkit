// Admission contract only. The sealed receipt fixture exercises the real
// verifier and hardening checks. Native installation is a separate journey.
import assert from "node:assert/strict";
import { rmSync } from "node:fs";
import { test } from "node:test";
import { admitInstalledQa } from "./release-qa-audit.mjs";
import {
  gateOpts, gitFixture, manifestOf, policyWith, refusing, releaseIdOf, SHA, writeHardenedReceipt,
} from "./release-qa-fixtures.mjs";

for (const platform of ["mac", "win"]) {
  test("matching installed QA is reported as passed on " + platform, (t) => {
    const root = gitFixture();
    t.after(() => rmSync(root, { recursive: true, force: true }));
    const releaseId = releaseIdOf(root);
    const manifest = manifestOf(root, releaseId);
    const { receipt } = writeHardenedReceipt(root, { platform, releaseId });
    const accepted = admitInstalledQa(gateOpts(root, releaseId, platform, { manifest }), {
      policy: policyWith(), pid: 1111, provider: "github-releases",
    });
    assert.equal(accepted.status, "passed");
    assert.equal(accepted.receiptDigest, receipt.digest);
  });

  test("an installed QA receipt that does not match is not called passed on " + platform, (t) => {
    const root = gitFixture();
    t.after(() => rmSync(root, { recursive: true, force: true }));
    const releaseId = releaseIdOf(root);
    const manifest = manifestOf(root, releaseId);
    const opts = gateOpts(root, releaseId, platform, { manifest });
    const warnings = [];
    const admit = (extra = {}) => admitInstalledQa({ ...opts, ...extra }, {
      policy: policyWith(), pid: 1111, provider: "github-releases", warn: (line) => warnings.push(line),
    });
    const refuse = (message, extra) => assert.throws(() => admit(extra), { code: "QA_ADMISSION_REFUSED", message });
    // Empty per-app policy defaults to warn. It cannot bypass the installed floor.
    refuse(/no installed QA receipt/);
    const tested = writeHardenedReceipt(root, { platform, releaseId });
    assert.equal(tested.receipt.status, "passed");
    assert.equal(admit().receiptDigest, tested.receipt.digest);
    refuse(/artifact hashes do not match/, { manifest: { ...manifest, files: [{ ...manifest.files[0], sha256: SHA("f") }] } });
    refuse(/release config changed/, { releaseConfigSha256: SHA("e") });
    refuse(/commit differs/, { manifest: { ...manifest, commit: "f".repeat(40) } });
    writeHardenedReceipt(root, { platform, releaseId, statuses: { "J-001": "failed" }, spawn: refusing });
    refuse(/receipt records a failed QA run/);
    const restored = writeHardenedReceipt(root, { platform, releaseId });
    assert.equal(admit().receiptDigest, restored.receipt.digest);
    assert.deepEqual(warnings, []);
  });
}

test("mobile qualification stays on the store track", (t) => {
  const repoRoot = gitFixture();
  t.after(() => rmSync(repoRoot, { recursive: true, force: true }));
  const manifest = manifestOf(repoRoot, releaseIdOf(repoRoot));
  for (const platform of ["ios", "android"]) {
    assert.equal(admitInstalledQa({ repoRoot, manifest, platform }).status, "not-applicable");
  }
});
