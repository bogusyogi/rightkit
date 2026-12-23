// GB-14 (GATE 37/E11): the gate's qualify record journals the protected installed-QA receipt by digest and reuses it only while the existing protected
// verifier still accepts that receipt over the current state; the record never stands alone on a manifest digest.
import "./test-support/broker-guard.mjs";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { QaAdmissionError } from "./release-qa-receipt.mjs";
import { installedQaReceiptDigest, qualifyReuseProblem } from "./qualify-reuse.mjs";

const DIGEST = "c".repeat(64);
const MANIFEST = "d".repeat(64);
const tmpDir = (t, prefix) => { const dir = fs.realpathSync.native(fs.mkdtempSync(path.join(os.tmpdir(), prefix))); t.after(() => fs.rmSync(dir, { recursive: true, force: true })); return dir; };
const sealedNow = { id: "app-1.0.0-00000000", manifest: "/m", digest: MANIFEST };

test("[GB-14] a record is reusable only with a receipt digest AND a passing protected verification of exactly that receipt", () => {
  const recorded = { ok: true, manifestSha256: MANIFEST, qaReceiptDigest: DIGEST };
  const verify = (admit) => () => { if (admit instanceof Error) throw admit; return { digest: admit }; };
  const problem = (over = {}, v = verify(DIGEST)) => qualifyReuseProblem({ recorded: { ...recorded, ...over }, sealedNow, repoRoot: "/r", platform: "win", verify: v, readFile: () => "{}" });
  assert.equal(problem(), null, "a valid identical protected receipt reuses");
  assert.match(problem({ qaReceiptDigest: undefined }), /carries no protected QA receipt digest/);
  assert.match(problem({ manifestSha256: "e".repeat(64) }), /sealed bytes differ/);
  assert.match(problem({ ok: false }), /no passed qualify result/);
  assert.match(problem({}, verify(new QaAdmissionError("protected policy bundle changed since the receipt was written"))), /no longer verifies: .*policy bundle changed/, "a policy change invalidates at once");
  assert.match(problem({}, verify(new QaAdmissionError("QA floor changed since the receipt was written"))), /floor changed/);
  assert.match(problem({}, verify(new QaAdmissionError("required check app.launch is not recorded in the receipt"))), /check coverage|required check/);
  assert.match(problem({}, verify("f".repeat(64))), /not the one the qualify record names/, "another receipt on disk is not the journaled one");
  assert.equal(qualifyReuseProblem({ recorded, sealedNow, repoRoot: "/r", platform: "win", verify: null }), null, "the publisher, which holds no receipt key, is held to the digests");
  assert.match(qualifyReuseProblem({ recorded: { ...recorded, qaReceiptDigest: undefined }, sealedNow, repoRoot: "/r", platform: "win", verify: null }), /no protected QA receipt digest/);
});

test("[GB-14] the default verifier is the EXISTING protected admission: with no receipt on disk the record does not stand", (t) => {
  const repoRoot = tmpDir(t, "rk-gb14-");
  const manifestFile = path.join(repoRoot, "release-manifest.json");
  fs.writeFileSync(manifestFile, JSON.stringify({ releaseId: sealedNow.id, files: [], commit: "x" }));
  const problem = qualifyReuseProblem({ recorded: { ok: true, manifestSha256: MANIFEST, qaReceiptDigest: DIGEST }, sealedNow: { ...sealedNow, manifest: manifestFile }, repoRoot, platform: "win" });
  assert.match(problem, /protected installed-QA receipt no longer verifies: no installed QA receipt for app-1.0.0-00000000/);
  assert.equal(installedQaReceiptDigest({ repoRoot, releaseId: sealedNow.id, platform: "win" }), null);
  assert.equal(installedQaReceiptDigest({ repoRoot, releaseId: "r", platform: "win", readReceipt: () => ({ digest: DIGEST }) }), DIGEST);
});
