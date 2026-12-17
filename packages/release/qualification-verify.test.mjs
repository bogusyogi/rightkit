import { test } from "node:test";
import assert from "node:assert/strict";
import { createHash, generateKeyPairSync, sign } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { ProvenanceError, canonicalJson, signedBytes, verifyProvenanceSignature } from "./receipt-signature.mjs";
import * as verifier from "./qualification-verify.mjs";
import { expectedStageCommands } from "./stage-commands.mjs";
import { readSeamStageReceipts } from "./unit-gate.mjs";

const sha = "a".repeat(40), tree = "b".repeat(40);
const HOST = "mac.test", BROKER_DIGEST = "9".repeat(64);
const DATA = "/data/rightkit", SNAP = `${DATA}/snapshots/repokey01`, VERDICTS = `${DATA}/class-a-verdicts`;
const PRIMARY = "/work/claude/app";
const unit = { kind: "cargo", name: "rightkit-decimal" };
const config = JSON.parse(fs.readFileSync(new URL("../../ci/gate.config.json", import.meta.url), "utf8"));
process.env.RIGHTKIT_CROSS_CC_DIR = fs.mkdtempSync(path.join(os.tmpdir(), "rk-qv-cross-cc-"));
process.on("exit", () => fs.rmSync(process.env.RIGHTKIT_CROSS_CC_DIR, { recursive: true, force: true }));
const expected = expectedStageCommands({ kind: unit.kind, unit: unit.name, config, platform: "darwin" });

function makeKey({ host = HOST } = {}) {
  const { publicKey, privateKey } = generateKeyPairSync("ec", { namedCurve: "P-256" });
  const jwk = publicKey.export({ format: "jwk" });
  const publicKeyHex = Buffer.concat([Buffer.from([4]), Buffer.from(jwk.x, "base64url"), Buffer.from(jwk.y, "base64url")]).toString("hex");
  const keyId = createHash("sha256").update(Buffer.from(publicKeyHex, "hex")).digest("hex");
  return { privateKey, keyId, pin: { publicKey: publicKeyHex, keyId, host, brokerDigest: BROKER_DIGEST }, host };
}
const key = makeKey();

const envelope = (signer, payload) => ({
  schema: "rustright.provenance.v1", payload,
  signature: { alg: "ES256", keyId: signer.keyId, value: sign("sha256", signedBytes(payload), { key: signer.privateKey, dsaEncoding: "ieee-p1363" }).toString("hex") },
});

let counter = 0;
const nextId = () => `job-${String(++counter).padStart(4, "0")}`;
const workspaceOf = (row) => (row.cwd === "." ? SNAP : `${SNAP}/${row.cwd}`);
const verdictOf = (row, commit = sha) => `${VERDICTS}/class-a-${commit.slice(0, 12)}-full-${row.cwd === "." ? "root" : createHash("sha256").update(row.cwd).digest("hex").slice(0, 12)}.json`;

function seamPayload(row, { signer = key, jobId = nextId(), argv = row.argvs[0], gate = {}, result = {}, over = {} } = {}) {
  const workspace = workspaceOf(row);
  return {
    host: signer.host, broker: { version: "test", brokerDigest: BROKER_DIGEST, clientDigest: "8".repeat(64) }, keyId: signer.keyId, jobId,
    nonce: `client-minted-${jobId}`, requestDigest: "7".repeat(64),
    request: { kind: "cargo", shim: "cargo", adapter: null, requestedArgv: argv, effectiveArgv: ["cargo", ...argv], workspace, workspaceRoot: PRIMARY, envDigest: "6".repeat(64), manifestDigest: null, outputs: null, timeoutMs: null, transformations: [] },
    result: { status: "SUCCEEDED", exitCode: 0, signal: null, reap: null, postChecks: null, ...result },
    terminalAt: "2026-11-09T00:00:00.000Z",
    gate: { commit: sha, tree, snapshot: SNAP, classA: verdictOf(row), snapshotUnchanged: true, ...gate },
    testExecutables: null, testExecutablesReason: null, outputDir: `${DATA}/targets/repokey01`,
    ...over,
  };
}
const seamReceipt = (row, options = {}) => {
  const signer = options.signer ?? key;
  const payload = seamPayload(row, options);
  return { id: payload.jobId, provenance: envelope(signer, payload) };
};

test("the signed qualification-receipt verifier is retired (GC-A27, RK-03): a hosted publish is admitted by the gate's exact-commit ci run, and only the shadow consolidated verifiers stay", () => {
  for (const name of ["verifyQualificationReceipts", "enrolledPins", "ATTESTED_STAGES", "verifyCiCompileReceipts"]) assert.equal(verifier[name], undefined, `${name} is gone`);
  assert.equal(fs.existsSync(new URL("./ci-compile-admission.mjs", import.meta.url)), false, "no CI compile proof module");
  assert.equal(typeof verifier.verifyConsolidatedQualificationJob, "function", "the R2.2 shadow verifier (the owner's decision) stays");
  assert.equal(typeof verifier.verifyConsolidatedNonSuccessJob, "function");
  assert.equal(typeof verifier.hostPathKey, "function");
});

test("the signature half checks the job, the host, the broker and the algorithm", () => {
  assert.equal(ProvenanceError.name, "ProvenanceError");
  const row = expected.compile.find((r) => r.direct !== true);
  const receipt = seamReceipt(row);
  const pins = key.pin;
  assert.equal(verifyProvenanceSignature(receipt, pins, receipt.id).jobId, receipt.id);
  assert.throws(() => verifyProvenanceSignature(receipt, pins, "job-other"), (e) => e.code === "job");
  assert.throws(() => verifyProvenanceSignature(receipt, { ...pins, host: "other.test" }, receipt.id), (e) => e.code === "host");
  assert.throws(() => verifyProvenanceSignature(receipt, { ...pins, brokerDigest: "1".repeat(64) }, receipt.id), (e) => e.code === "runtime");
  assert.throws(() => verifyProvenanceSignature({ ...receipt, provenance: { ...receipt.provenance, signature: { ...receipt.provenance.signature, alg: "RS256" } } }, pins, receipt.id), (e) => e.code === "alg");
});

test("canonical JSON sorts keys by bytes and refuses what Rust would print differently", () => {
  assert.equal(canonicalJson({ b: 1, a: [true, null, "x\"\\\u0001"], "\u{1F600}": 2, "￿": 3 }), '{"a":[true,null,"x\\"\\\\\\u0001"],"b":1,"￿":3,"\u{1F600}":2}');
  assert.throws(() => canonicalJson({ n: 1.5 }), /safe integers/);
});

test("readSeamStageReceipts reads the receipt each verified seam ledger row names, checks its digest and tells stages apart by the ids seen before", async () => {
  const os = await import("node:os");
  const path = await import("node:path");
  const { appendLedger, UNSCOPED } = await import("./cargo-ledger.mjs");
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-seam-ledger-"));
  try {
    const rows = expected.compile.filter((r) => r.direct !== true);
    const files = rows.map((row, index) => {
      const receipt = { ...seamReceipt(row), terminalAt: "2026-11-09T00:00:00.000Z" };
      const file = path.join(dir, `receipt-${index}.json`);
      const text = `${JSON.stringify(receipt)}\n`;
      fs.writeFileSync(file, text);
      return { receipt, file, sha: createHash("sha256").update(text).digest("hex") };
    });
    const ledger = path.join(dir, "ledger");
    files.forEach((f, i) => appendLedger(ledger, UNSCOPED, { id: `call-${i}`, mode: "seam", shim: "cargo", cwd: SNAP, argv: rows[i].argvs[0], status: "verified", settled: true, requestId: f.receipt.id, receipt: f.file, receiptSha256: f.sha, outputDir: `${DATA}/targets/repokey01` }));
    appendLedger(ledger, UNSCOPED, { id: "failed", mode: "seam", cwd: SNAP, argv: ["build"], status: "failed", settled: true });
    appendLedger(ledger, UNSCOPED, { id: "pending", mode: "seam", cwd: SNAP, argv: ["build"], status: "pending", settled: false });
    appendLedger(ledger, UNSCOPED, { id: "carrier", cwd: SNAP, argv: ["build"], status: "verified", requestId: "carrier-job" });
    const got = readSeamStageReceipts(ledger);
    assert.deepEqual(got.map((r) => r.id), files.map((f) => f.receipt.id));
    assert.deepEqual(Object.keys(got[0]).sort(), ["id", "provenance"]);
    assert.deepEqual(readSeamStageReceipts(ledger, new Set(["call-0"])).map((r) => r.id), files.slice(1).map((f) => f.receipt.id));
    fs.writeFileSync(files[0].file, "{}\n");
    assert.throws(() => readSeamStageReceipts(ledger), /sha256 differs/);
    fs.rmSync(files[0].file);
    assert.throws(() => readSeamStageReceipts(ledger), /cannot be read/);
    assert.deepEqual(readSeamStageReceipts(path.join(dir, "nothing")), []);
  } finally { fs.rmSync(dir, { recursive: true, force: true }); }
});

test("S25: the preflight verdict is <GATE_HOME>/results/<repoKey>/<commit>/preflight.json, matched on commit, tree, pass and the expected checks", () => {
  const repoKey = "0123456789abcdef";
  const file = `/home/gate/results/${repoKey}/${sha}/preflight.json`;
  const exp = { repoKey, commit: sha, tree, checkIds: ["standard", "fmt"] };
  const verdict = (over = {}) => ({ schema: "rustright.preflight/1", commit: sha, tree, status: "pass", checks: [{ id: "standard", status: "pass" }, { id: "fmt", status: "cached" }], counts: { pass: 2, fail: 0, total: 2 }, ...over });
  const ask = (body, over = {}) => {
    const raw = Buffer.from(JSON.stringify(body));
    return verifier.verifyPreflightVerdict({ path: file, sha256: createHash("sha256").update(raw).digest("hex"), platform: "linux", expected: exp, read: () => raw, ...over });
  };
  assert.ok(ask(verdict()));
  for (const bad of [{ commit: "c".repeat(40) }, { tree: "c".repeat(40) }, { status: "fail" }, { schema: "rightkit.class-a-verdict/1" }, { checks: [{ id: "standard", status: "pass" }], counts: { pass: 1, fail: 0, total: 1 } }, { checks: [{ id: "standard", status: "pass" }, { id: "fmt", status: "fail" }] }, { counts: { pass: 1, fail: 1, total: 2 } }]) {
    assert.throws(() => ask(verdict(bad)), /publication admission refused/, JSON.stringify(bad));
  }
  // The old write-once verdict folder and another commit's results are not accepted; neither is a digest that differs.
  assert.throws(() => ask(verdict(), { path: `/home/gate/verdicts/${repoKey}/${sha}/${"d".repeat(64)}.json` }), /results\/<repoKey>\/<commit>\/preflight\.json/);
  assert.throws(() => ask(verdict(), { path: `/home/gate/results/${repoKey}/${"c".repeat(40)}/preflight.json` }), /not the requested repository and commit/);
  assert.throws(() => ask(verdict(), { sha256: "e".repeat(64) }), /digest differs/);
  const source = fs.readFileSync(new URL("./qualification-verify.mjs", import.meta.url), "utf8");
  assert.doesNotMatch(source, /\/verdicts\/\$\{/, "no read of <GATE_HOME>/verdicts/");
});
