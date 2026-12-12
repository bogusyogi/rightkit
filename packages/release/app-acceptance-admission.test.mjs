import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { createHash, generateKeyPairSync, sign } from "node:crypto";
import { admitAppAcceptanceResult, APP_ACCEPTANCE_VERDICT_SCHEMA, APP_JUDGE_FILES, FULL_QUALIFICATION_TIER, HOST_PROMOTION_LINE_IDS, HOST_PROMOTION_TIER, RETIRED_TWELVE_LINE_SCHEMA, appJudgeFileHashes } from "./app-acceptance-admission.mjs";
import { LINES as APP_LINES } from "./app-acceptance-lines.mjs";
import { admitFromFiles, gateReleaseGuard, GATE_PACKAGE } from "./gate-release-admission.mjs";
import { CONTRACT_FILE, archiveIdentity } from "./legacy-contract-receipt.mjs";
import { claimSignedBytes, PUBLICATION_CLAIM_SCHEMA } from "./receipt-signature.mjs";

const sha = (b) => createHash("sha256").update(b).digest("hex");
function makeKey(host, brokerDigest) {
  const { publicKey, privateKey } = generateKeyPairSync("ec", { namedCurve: "P-256" });
  const jwk = publicKey.export({ format: "jwk" });
  const publicKeyHex = Buffer.concat([Buffer.from([4]), Buffer.from(jwk.x, "base64url"), Buffer.from(jwk.y, "base64url")]).toString("hex");
  return { privateKey, pin: { publicKey: publicKeyHex, keyId: sha(Buffer.from(publicKeyHex, "hex")), host, brokerDigest } };
}
const BROKER = "d".repeat(64); const HOST = "BOGUS-DELL";
const key = makeKey(HOST, BROKER); const other = makeKey(HOST, BROKER);
const COMMIT = "c".repeat(40); const TREE = "9".repeat(40); const RUN = "1".repeat(64);
const archiveBytes = Buffer.from("the packed gate archive"); const archive = archiveIdentity(archiveBytes);
const sourceOf = (over = {}) => Buffer.from(JSON.stringify({ schema: "rustright.trusted-gate-source/1", package: "@rightkit/release", version: "0.6.62", integrity: archive.integrity, sha256: archive.sha256, origin: "ci-artifact", ...over }));
const manifestOf = (source) => Buffer.from(`./node_modules/@rightkit/release/package.json\tfile\t-\t${"3".repeat(64)}\n./trusted-gate-source.json\tfile\t-\t${sha(source)}\n`);
const sourceBytes = sourceOf(); const manifestBytes = manifestOf(sourceBytes); const SEALED = sha(manifestBytes);
const pipeline = { attestation: { win32: key.pin } };
const contractText = fs.readFileSync(CONTRACT_FILE, "utf8");

function claim(n, { signer = key, commit = COMMIT, tree = TREE, command = "clippy", extra = {} } = {}) {
  const jobId = `job-${n}`;
  const payload = { schema: PUBLICATION_CLAIM_SCHEMA, keyId: signer.pin.keyId, host: signer.pin.host, broker: { brokerDigest: signer.pin.brokerDigest, version: "rustright-x" }, jobId, nonce: String(n).repeat(64).slice(0, 64), gate: { commit, tree }, result: { status: "SUCCEEDED", exitCode: 0 }, command, payloadSha256: "5".repeat(64), ...extra };
  const doc = { id: jobId, publication: { schema: PUBLICATION_CLAIM_SCHEMA, payload, signature: { alg: "ES256", keyId: signer.pin.keyId, value: sign("sha256", claimSignedBytes(payload), { key: signer.privateKey, dsaEncoding: "ieee-p1363" }).toString("hex") } } };
  const bytes = Buffer.from(JSON.stringify(doc));
  return { jobId, bytes, entry: { requestId: jobId, claimSha256: sha(bytes) } };
}
const refused = (r, re) => { assert.equal(r.ok, false, "must be refused"); assert.match(r.problems.join(" | "), re); };

test("contract-nn.json names the real-app judge's files and the contract's hash, and keeps the hashes of the retired contract test", async () => {
  const listed = JSON.parse(fs.readFileSync(new URL("./contract-nn.json", import.meta.url), "utf8"));
  assert.deepEqual(Object.keys(listed), ["schema", "contractSha256", "runnerFiles", "ids", "retiredRunner"]);
  assert.equal(listed.schema, "rightkit.contract-nn/1");
  assert.equal(listed.contractSha256, sha(Buffer.from(contractText.replace(/\r\n/g, "\n"))), "docs/GATE-CONTRACT.md changed: write its sha256 into packages/release/contract-nn.json (contractSha256)");
  assert.deepEqual(listed.runnerFiles, [...APP_JUDGE_FILES].sort(), "the sealed list names the files that judge the real-app acceptance");
  for (const name of listed.runnerFiles) assert.ok(fs.existsSync(new URL(`./${name}`, import.meta.url)), `${name} is in the package`);
  assert.ok(listed.runnerFiles.includes("acceptance-lines.mjs"));
  assert.ok(listed.ids.length > 0 && listed.ids.every((id) => /^NN\d\d$/.test(id)));
  const files = JSON.parse(fs.readFileSync(new URL("./package.json", import.meta.url), "utf8")).files;
  assert.ok(files.includes("*.json") && files.includes("*.mjs"), "the package carries contract-nn.json and the judge");
  for (const gone of ["./acceptance-cases.json", "./acceptance-run.mjs", "./acceptance-result.mjs", "./acceptance-lines.test.mjs", "./acceptance-cases.test.mjs"]) assert.equal(fs.existsSync(new URL(gone, import.meta.url)), false, `${gone} was deleted`);
  assert.equal(fs.existsSync(new URL("./acceptance-callers.mjs", import.meta.url)), true, "acceptance-callers.mjs is restored for AA20");
  const reader = await import("./acceptance-lines.mjs"); const facts = await import("./acceptance-cases.mjs");
  for (const judge of ["judgeRun", "readAcceptanceLines", "parseAcceptanceLines", "CHECK_IDS"]) assert.equal(judge in reader, false, `acceptance-lines.mjs still exports ${judge}`);
  for (const judge of ["decideAll", "decideCase", "decideRealBuild", "LINE_IDS"]) assert.equal(judge in facts, false, `acceptance-cases.mjs still exports ${judge}`);
  const retired = listed.retiredRunner;
  assert.equal(retired.retiredIn, "rightkit#1514 step 9");
  for (const field of ["contractSha256", "budgetsSha256", "runnerSha256"]) assert.match(retired[field], /^[0-9a-f]{64}$/, field);
  assert.equal(retired.ids.length, 43); assert.deepEqual(retired.signedLaunches.map((l) => l.label), ["S12:crate", "S12:manifest"]);
  assert.ok(retired.runnerFiles.some((f) => f.name === "gate-acceptance.mjs" && f.sha256 === retired.runnerSha256), "the retired runner's own hash is in its file list");
  assert.ok(retired.runnerFiles.every((f) => /^[0-9a-f]{64}$/.test(f.sha256) && !f.name.includes("..")));
  for (const gone of ["./gate-acceptance.mjs", "../../ci/gate-acceptance-budgets.json"]) assert.equal(fs.existsSync(new URL(gone, import.meta.url)), false, `${gone} was deleted`);
});

test("9.6 an old contract-test receipt is still read, against the retired runner's recorded hashes, and is refused when it is not that runner's", () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-legacy-"));
  try {
    fs.mkdirSync(path.join(dir, "job-claims"));
    const receiptFile = path.join(dir, "receipt.json"); const archiveFile = path.join(dir, "a.tgz");
    fs.writeFileSync(archiveFile, archiveBytes);
    const old = { schema: "rightkit.contract-test-receipt/1", jobClaims: "job-claims", host: "dell", gate: { kind: "candidate", sealedSha256: SEALED }, contractSha256: "a".repeat(64), runnerSha256: "e".repeat(64), budgetsSha256: "b".repeat(64), jobs: [] };
    fs.writeFileSync(receiptFile, JSON.stringify(old));
    const pipelineFile = path.join(dir, "pipeline.json"); fs.writeFileSync(pipelineFile, JSON.stringify(pipeline));
    const result = admitFromFiles({ receiptFile, archiveFile, commit: COMMIT, pipelineFile, treeOf: () => TREE });
    refused(result, /./);
    const text = result.problems.join(" | ");
    assert.doesNotMatch(text, /cannot be read/, "nothing it reads is missing from the tree");
    for (const re of [/the contract changed after the dell receipt was written/, /the runner changed after the dell receipt was written/, /judged against other budgets/, /runner files are not this runner's; not listed: background-process\.mjs/, /launch S12:crate cannot be served from a cache/]) assert.match(text, re);
  } finally { fs.rmSync(dir, { recursive: true, force: true }); }
});

test("the contract's GC-A27 table is the twenty-one real-app lines, word for word as the judge has them", () => {
  for (const l of APP_LINES) assert.ok(contractText.includes(`| \`${l.id}\` | ${l.line} |`), `docs/GATE-CONTRACT.md GC-A27 does not carry ${l.id} as the judge words it`);
  assert.equal(APP_LINES.length, 21);
});

test("real-app acceptance verdict admission accepts valid full and baseline runs and refuses violations", () => {
  // The live app-acceptance.json may carry null limits (not yet measured); a release is admitted only on positive finite limits, so the positive fixture uses synthetic config bytes and their own hash.
  const liveConfigBytes = fs.readFileSync(new URL("./app-acceptance.json", import.meta.url));
  const liveConfig = JSON.parse(String(liveConfigBytes));
  const withLimits = (limitsMs) => Buffer.from(JSON.stringify({ ...liveConfig, limitsMs }));
  const positiveLimits = Object.fromEntries(Object.entries(liveConfig.limitsMs).map(([app, phases]) => [app, Object.fromEntries(Object.keys(phases).map((p, i) => [p, 60000 + i]))]));
  assert.ok("twice-1" in positiveLimits.heardright && "twice-2" in positiveLimits.heardright, "heardright's limits cover both twice launches");
  const appConfigBytes = withLimits(positiveLimits);
  const liveHashes = appJudgeFileHashes();
  for (const f of APP_JUDGE_FILES) assert.match(String(liveHashes[f]), /^[0-9a-f]{64}$/, f);
  const appJudgeFiles = { ...liveHashes, "app-acceptance.json": sha(appConfigBytes) };
  const APP_NAMES = JSON.parse(String(appConfigBytes)).apps.map((a) => a.name);
  assert.deepEqual(APP_NAMES, ["heardright", "coderight", "pulse"], "GC-A27 names the three apps");
  const hex = (n) => n.toString(16).padStart(2, "0").repeat(20);
  const APPS = APP_NAMES.map((name, i) => ({ name, base: hex(0x10 + i), baseTree: hex(0x20 + i), next: hex(0x30 + i), nextTree: hex(0x40 + i) }));
  const APP_BASE = APPS[0].base; const APP_BASE_TREE = APPS[0].baseTree; const APP_NEXT_TREE = APPS[0].nextTree;
  const cBase = claim(10, { commit: APP_BASE, tree: APP_BASE_TREE });
  const cNext = claim(11, { commit: APPS[0].next, tree: APP_NEXT_TREE });
  const cOthers = APPS.slice(1).map((a, i) => claim(20 + i, { commit: a.base, tree: a.baseTree }));
  const makeLines = (over = {}) => Object.fromEntries(APP_LINES.map((l) => [l.id, { line: l.line, words: l.words, status: over[l.id] ?? "pass", detail: "ok" }]));
  const appFixture = (over = {}, claims = [cBase, cNext, ...cOthers]) => {
    const bundle = new Map(claims.map((c) => [c.jobId, c.bytes]));
    const result = {
      schema: APP_ACCEPTANCE_VERDICT_SCHEMA, runId: RUN, host: "dell", commit: COMMIT, tree: TREE,
      gate: { path: `D:\\gates\\trusted-gates\\candidates\\${SEALED}\\node_modules\\@rightkit\\release\\bin\\rightkit-gate.mjs`, sealedSha256: SEALED },
      judgeFiles: { ...appJudgeFiles }, judgeFilesAreRunners: true, pass: true,
      jobClaims: "job-claims", gateSeal: "gate-seal",
      apps: APPS.map((a) => ({ ...a })),
      lines: makeLines(), jobs: claims.map((c) => c.entry), ...over,
    };
    const readJob = (id) => { if (!bundle.has(id)) throw Object.assign(new Error("absent"), { code: "ENOENT" }); return bundle.get(id); };
    return { result, readJob, bundle };
  };
  const admitApp = (f, over = {}) => admitAppAcceptanceResult({ result: f.result, readJob: f.readJob, archiveBytes, commit: COMMIT, tree: TREE, pipeline, appJudgeFiles, appConfigBytes, manifestBytes, sourceBytes, ...over });
  assert.deepEqual(admitApp(appFixture()).problems, []);
  assert.equal(admitApp(appFixture()).ok, true);
  assert.equal(admitApp(appFixture({ judgedAgain: false })).ok, true, "an original run passes");
  // GC-A27 / AA14: null or unset limits are refused even when the verdict claims AA14 passed.
  const nulledLimits = (mutate) => { const l = JSON.parse(JSON.stringify(positiveLimits)); mutate(l); return withLimits(l); };
  refused(admitApp(appFixture({ lines: makeLines({ AA14: "pass" }) }), { appConfigBytes: withLimits(Object.fromEntries(Object.entries(positiveLimits).map(([a, p]) => [a, Object.fromEntries(Object.keys(p).map((k) => [k, null]))]))) }), /limitsMs leaves 11 limit\(s\) unset.*heardright\/twice-1/);
  refused(admitApp(appFixture(), { appConfigBytes: nulledLimits((l) => { l.heardright["twice-2"] = null; }) }), /heardright\/twice-2/);
  refused(admitApp(appFixture(), { appConfigBytes: nulledLimits((l) => { delete l.heardright["twice-1"]; }) }), /heardright\/twice-1/);
  refused(admitApp(appFixture(), { appConfigBytes: nulledLimits((l) => { l.pulse.next = 0; }) }), /pulse\/next/);
  refused(admitApp(appFixture(), { appConfigBytes: nulledLimits((l) => { l.coderight.first = -5; }) }), /coderight\/first/);
  refused(admitApp(appFixture(), { appConfigBytes: nulledLimits((l) => { l.coderight.repeat = "60000"; }) }), /coderight\/repeat/);
  refused(admitApp(appFixture(), { appConfigBytes: nulledLimits((l) => { delete l.pulse; }) }), /pulse \(no limits at all\)/);
  refused(admitApp(appFixture(), { appConfigBytes: nulledLimits((l) => { l.pulse = {}; }) }), /pulse\/first, pulse\/repeat, pulse\/next/);
  refused(admitApp(appFixture(), { appConfigBytes: Buffer.from(JSON.stringify({ ...liveConfig, limitsMs: undefined })) }), /no limitsMs object/);
  // --judge-only verdicts can never admit a release.
  refused(admitApp(appFixture({ judgedAgain: true })), /--judge-only \(judgedAgain=true\)/);
  // Exact distinct app multiplicity.
  refused(admitApp(appFixture({ apps: [...APPS, { ...APPS[0] }] })), /lists app heardright 2 times/);
  refused(admitApp(appFixture({ apps: [...APPS, { ...APPS[0], base: hex(0x60), baseTree: hex(0x61), next: hex(0x62), nextTree: hex(0x63) }] })), /lists app heardright 2 times/);
  refused(admitApp(appFixture({ apps: [...APPS, { base: hex(0x60), baseTree: hex(0x61), next: hex(0x62), nextTree: hex(0x63) }] })), /lists an app with no name/);
  refused(admitApp(appFixture({ lines: makeLines({ AA14: "not measured" }), baselineUnmeasured: true })), /AA14 is "not measured"/);
  refused(admitApp(appFixture({ lines: makeLines({ AA11: "not measured" }) })), /AA11/);
  refused(admitApp(appFixture({ judgeFilesAreRunners: false })), /judgeFilesAreRunners/);
  refused(admitApp(appFixture({ apps: APPS.slice(0, 2).map((a) => ({ ...a })) }, [cBase, cNext, cOthers[0]])), /no run of pulse/);
  refused(admitApp(appFixture({}, [cBase, cNext, cOthers[0]])), /no verified broker job is signed for pulse/);
  refused(admitApp(appFixture({}, [cBase, cNext, cOthers[0], claim(21, { commit: APPS[2].base, tree: APPS[2].baseTree, extra: { result: { status: "FAILED", exitCode: 1 } } })])), /job-21.*not SUCCEEDED\/0.*no verified broker job is signed for pulse/);
  refused(admitApp(appFixture({}, [cBase, cNext, cOthers[0], claim(21, { commit: APPS[2].base, tree: APPS[2].baseTree, extra: { nonce: " " } })])), /job-21: the broker signed no nonce/);
  refused(admitApp(appFixture({ apps: APPS.map((a, i) => (i === 1 ? { ...a, base: APPS[0].base, baseTree: APPS[0].baseTree } : { ...a })) })), /name the same commit and tree/);
  refused(admitApp(appFixture({ apps: [...APPS, { name: "other", base: hex(0x50), baseTree: hex(0x51), next: hex(0x52), nextTree: hex(0x53) }] })), /"other", which app-acceptance\.json does not/);
  refused(admitApp(appFixture(), { appConfigBytes: Buffer.from(JSON.stringify({ apps: [{ name: "heardright" }] })) }), /at least 3 distinct apps/);
  refused(admitApp(appFixture({ lines: makeLines({ AA21: "fail" }) })), /AA21/);
  refused(admitApp(appFixture({ lines: makeLines({ AA03: "fail" }) })), /AA03/);
  refused(admitApp(appFixture({ judgeFiles: { ...appJudgeFiles, "app-acceptance-run.mjs": "0".repeat(64) } })), /judge file app-acceptance-run\.mjs/);
  refused(admitApp(appFixture({ gate: { path: "x", sealedSha256: "0".repeat(64) } })), /seal to archive/);
  refused(admitApp(appFixture({ host: "other" })), /not a host/);
  { const f = appFixture(); f.bundle.delete("job-10"); refused(admitApp(f), /job-10.*not in the bundle/); }
  refused(admitApp(appFixture({}, [cBase, claim(12, { commit: "f".repeat(40), tree: APP_NEXT_TREE })])), /job-12.*app commits/);
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-app-adm-"));
  try {
    const f = appFixture();
    fs.writeFileSync(path.join(dir, "app-verdict.json"), JSON.stringify(f.result));
    fs.mkdirSync(path.join(dir, "job-claims"), { recursive: true });
    for (const [id, bytes] of f.bundle) fs.writeFileSync(path.join(dir, "job-claims", `${id}.json`), bytes);
    fs.mkdirSync(path.join(dir, "gate-seal"), { recursive: true });
    fs.writeFileSync(path.join(dir, "gate-seal", "manifest.txt"), manifestBytes);
    fs.writeFileSync(path.join(dir, "gate-seal", "trusted-gate-source.json"), sourceBytes);
    const archiveFile = path.join(dir, "pkg.tgz"); fs.writeFileSync(archiveFile, archiveBytes);
    const pipelineFile = path.join(dir, "pipeline.json"); fs.writeFileSync(pipelineFile, JSON.stringify(pipeline));
    const repoRoot = path.join(dir, "checkout"); const releaseDir = path.join(repoRoot, "packages", "release");
    fs.mkdirSync(releaseDir, { recursive: true });
    for (const name of APP_JUDGE_FILES) fs.copyFileSync(new URL(`./${name}`, import.meta.url), path.join(releaseDir, name));
    fs.writeFileSync(path.join(releaseDir, "app-acceptance.json"), appConfigBytes);
    const viaRoot = admitFromFiles({ receiptFile: path.join(dir, "app-verdict.json"), archiveFile, commit: COMMIT, pipelineFile, treeOf: () => TREE, repoRoot });
    assert.deepEqual(viaRoot.problems, []); assert.equal(viaRoot.ok, true, "the judge files are read from the named checkout's packages/release");
    fs.writeFileSync(path.join(releaseDir, "app-acceptance.json"), withLimits(Object.fromEntries(Object.entries(positiveLimits).map(([a, p]) => [a, Object.fromEntries(Object.keys(p).map((k) => [k, null]))]))));
    refused(admitFromFiles({ receiptFile: path.join(dir, "app-verdict.json"), archiveFile, commit: COMMIT, pipelineFile, treeOf: () => TREE, repoRoot }), /limitsMs leaves 11 limit\(s\) unset/);
    fs.writeFileSync(path.join(releaseDir, "app-acceptance.json"), appConfigBytes);
    fs.appendFileSync(path.join(releaseDir, "app-acceptance-lines.mjs"), "\n// edited\n");
    refused(admitFromFiles({ receiptFile: path.join(dir, "app-verdict.json"), archiveFile, commit: COMMIT, pipelineFile, treeOf: () => TREE, repoRoot }), /judge file app-acceptance-lines\.mjs/);
  } finally { fs.rmSync(dir, { recursive: true, force: true }); }
});

test("a twelve-line fixture result is refused by name, and a refused real-app verdict throws before the publish entry starts npm", () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-acc-adm-"));
  try {
    const archiveFile = path.join(dir, "pkg.tgz"); fs.writeFileSync(archiveFile, archiveBytes);
    const pipelineFile = path.join(dir, "rk-pipeline.json"); fs.writeFileSync(pipelineFile, JSON.stringify(pipeline));
    const receiptFile = path.join(dir, "result.json");
    fs.writeFileSync(receiptFile, JSON.stringify({ schema: RETIRED_TWELVE_LINE_SCHEMA, pass: true, lines: [], jobs: [], jobClaims: "job-claims", gateSeal: "gate-seal" }));
    const old = admitFromFiles({ receiptFile, archiveFile, commit: COMMIT, pipelineFile, treeOf: () => TREE });
    refused(old, /twelve-line fixture acceptance, removed on 30 Nov 2026.*real-app acceptance verdict/);
    let publishes = 0;
    const enter = () => { gateReleaseGuard({ name: GATE_PACKAGE, archiveFile, commit: COMMIT, admit: (a) => admitFromFiles({ receiptFile, archiveFile: a.archiveFile, commit: a.commit, pipelineFile, treeOf: () => TREE }) }); publishes += 1; };
    assert.throws(enter, /is not published without the gate's own stored output .* does not admit it \(\d+ problem\(s\)\)/); assert.equal(publishes, 0, "no publish after the twelve-line result");
    const lines = Object.fromEntries(APP_LINES.map((l) => [l.id, { line: l.line, words: l.words, status: l.id === "AA06" ? "fail" : "pass", detail: "x" }]));
    fs.writeFileSync(receiptFile, JSON.stringify({ schema: APP_ACCEPTANCE_VERDICT_SCHEMA, host: "dell", commit: COMMIT, tree: TREE, gate: { path: "x", sealedSha256: SEALED }, judgeFiles: appJudgeFileHashes(), pass: false, jobClaims: "job-claims", gateSeal: "gate-seal", apps: [], lines, jobs: [] }));
    assert.throws(enter, /AA06 is "fail"/); assert.equal(publishes, 0, "no publish after a failed line");
  } finally { fs.rmSync(dir, { recursive: true, force: true }); }
});

test("GC-A34 Tier 1 (host promotion): one app, eight lines, no limits needed; anything else is judged as Tier 2", () => {
  const configBytes = fs.readFileSync(new URL("./app-acceptance.json", import.meta.url));
  const config = JSON.parse(String(configBytes));
  assert.equal(config.hostPromotion.app, "pulse", "Tier 1 runs on Pulse, the fast real app");
  assert.deepEqual([...HOST_PROMOTION_LINE_IDS], ["AA01", "AA02", "AA06", "AA08", "AA09", "AA11", "AA12", "AA13"]);
  const clause = contractText.slice(contractText.indexOf("[GC-A34]"));
  assert.ok(contractText.includes("[GC-A34]"), "docs/GATE-CONTRACT.md carries GC-A34");
  for (const id of HOST_PROMOTION_LINE_IDS) assert.ok(clause.slice(0, 4000).includes(`\`${id}\``), `GC-A34 names ${id}`);
  const appJudgeFiles = appJudgeFileHashes();
  const hex = (n) => n.toString(16).padStart(2, "0").repeat(20);
  const pulse = { name: "pulse", base: hex(0x70), baseTree: hex(0x71), next: hex(0x72), nextTree: hex(0x73) };
  const heard = { name: "heardright", base: hex(0x74), baseTree: hex(0x75), next: hex(0x76), nextTree: hex(0x77) };
  const cPulse = claim(30, { commit: pulse.base, tree: pulse.baseTree });
  const cHeard = claim(31, { commit: heard.base, tree: heard.baseTree });
  const lines = (over = {}) => Object.fromEntries(APP_LINES.map((l) => [l.id, { status: over[l.id] ?? (HOST_PROMOTION_LINE_IDS.includes(l.id) ? "pass" : l.id === "AA03" ? "fail" : "not measured"), detail: "" }]));
  const verdict = (over = {}, claims = [cPulse]) => {
    const bundle = new Map(claims.map((c) => [c.jobId, c.bytes]));
    const result = { schema: APP_ACCEPTANCE_VERDICT_SCHEMA, tier: HOST_PROMOTION_TIER, runId: RUN, host: "dell", commit: COMMIT, tree: TREE, gate: { path: "x", sealedSha256: SEALED },
      judgeFiles: { ...appJudgeFiles }, judgeFilesAreRunners: true, pass: true, jobClaims: "job-claims", gateSeal: "gate-seal", apps: [{ ...pulse }], lines: lines(), jobs: claims.map((c) => c.entry), ...over };
    return { result, readJob: (id) => { if (!bundle.has(id)) throw Object.assign(new Error("absent"), { code: "ENOENT" }); return bundle.get(id); } };
  };
  const admit = (f, over = {}) => admitAppAcceptanceResult({ result: f.result, readJob: f.readJob, archiveBytes, commit: COMMIT, tree: TREE, pipeline, appJudgeFiles, appConfigBytes: configBytes, manifestBytes, sourceBytes, ...over });
  const ok = admit(verdict());
  assert.deepEqual(ok.problems, [], "a Tier 1 verdict needs no time limits and none of the Tier 2 lines");
  assert.equal(ok.facts.tier, HOST_PROMOTION_TIER);
  refused(admit(verdict({ lines: lines({ AA11: "not measured" }) })), /AA11 is "not measured"/);
  refused(admit(verdict({ lines: lines({ AA06: "fail" }) })), /AA06 is "fail"/);
  refused(admit(verdict({ judgedAgain: true })), /judgedAgain=true/);
  refused(admit(verdict({ apps: [{ ...pulse }, { ...heard }] }, [cPulse, cHeard])), /"heardright", which a Tier 1 verdict \(app-acceptance\.json hostPromotion\.app\) does not/);
  refused(admit(verdict({ apps: [{ ...heard }] }, [cHeard])), /no run of pulse/);
  refused(admit(verdict({}, [cHeard])), /job-31.*not one of the result's app commits/);
  refused(admit(verdict(), { appConfigBytes: Buffer.from(JSON.stringify({ ...config, hostPromotion: undefined })) }), /names no hostPromotion\.app/);
  refused(admit(verdict(), { appConfigBytes: Buffer.from(JSON.stringify({ ...config, hostPromotion: { app: "other" } })) }), /hostPromotion\.app "other" is not one of its apps/);
  for (const tier of [undefined, 2, "1", true]) {
    const asFull = admit(verdict({ tier }));
    refused(asFull, /AA03 is "fail"/);
    assert.equal(asFull.facts.tier, FULL_QUALIFICATION_TIER, `tier ${JSON.stringify(tier)} is judged as Tier 2`);
    assert.match(asFull.problems.join(" | "), /no run of heardright/);
  }
});

test("GC-A34: a run served from the cache is proven by the signed receipts of the jobs whose results it reused, and such a verdict admits", async () => {
  const { reusedClaimsOf } = await import("./app-acceptance-run.mjs");
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-reused-"));
  try {
    const decisionsDir = path.join(dir, "decisions"); const store = path.join(dir, "store"); const receipts = path.join(dir, "receipts");
    for (const d of [decisionsDir, store, receipts]) fs.mkdirSync(d);
    const hex = (n) => n.toString(16).padStart(2, "0").repeat(20);
    const pulse = { name: "pulse", base: hex(0x70), baseTree: hex(0x71), next: hex(0x72), nextTree: hex(0x73) };
    const k = (n) => n.toString(16).padStart(64, "0");
    const receiptOf = (n, extra = {}) => {
      const c = claim(n, { commit: pulse.base, tree: pulse.baseTree, extra });
      const doc = JSON.parse(String(c.bytes));
      const bytes = Buffer.from(JSON.stringify({ id: doc.id, provenance: { payload: { jobId: doc.id }, signature: "s" }, publication: doc.publication }));
      const file = path.join(receipts, `${doc.id}.json`); fs.writeFileSync(file, bytes);
      return { c, file, sha: sha(bytes), id: doc.id };
    };
    const stored = (key, r) => fs.writeFileSync(path.join(store, `${key}.json`), JSON.stringify({ key, row: { status: "pass", snapshotEvidence: { receiptPath: r.file, receiptSha256: r.sha, requestId: r.id } } }));
    const r1 = receiptOf(40); const r2 = receiptOf(41); const r3 = receiptOf(42); const r4 = receiptOf(43, { broker: { brokerDigest: "e".repeat(64), version: "rustright-old" } });
    stored(k(1), r1); stored(k(3), r2); stored(k(5), r3); stored(k(6), r4);
    fs.appendFileSync(r3.file, " ");
    const decide = (name, doc) => fs.writeFileSync(path.join(decisionsDir, name), JSON.stringify(doc));
    decide("a.json", { commit: pulse.base, retained: [{ status: "pass", key: k(1) }, { status: "pass", key: k(2), source: { key: k(3) } }, { status: "fail", key: k(4) }, { status: "pass", key: k(5) }, { status: "pass", key: k(6) }] });
    decide("other-commit.json", { commit: hex(0x99), retained: [{ status: "pass", key: k(1) }] });
    decide("old.json", { commit: pulse.base, retained: [{ status: "pass", key: k(1) }] });
    const now = Date.now();
    fs.utimesSync(path.join(decisionsDir, "old.json"), new Date(now - 3_600_000), new Date(now - 3_600_000));
    const claims = reusedClaimsOf({ decisionsDir, storeDirs: [path.join(dir, "absent"), store], commit: pulse.base, fromMs: now - 60_000, toMs: now + 60_000, brokerDigest: BROKER });
    assert.deepEqual(claims.map((c) => c.id).sort(), [r1.id, r2.id].sort(), "the result itself and the invocation it came from; a failed row, a tampered receipt, a receipt another broker runtime signed and other commits' records count for nothing");
    assert.deepEqual(reusedClaimsOf({ decisionsDir, storeDirs: [store], commit: pulse.base, fromMs: now - 60_000, toMs: now + 60_000, brokerDigest: null }), [], "with no pinned broker nothing is listed");
    assert.ok(claims.every((c) => c.reused === true && c.sha256 === sha(c.bytes)));
    assert.deepEqual(reusedClaimsOf({ decisionsDir, storeDirs: [store], commit: pulse.base, fromMs: now + 3_600_000, toMs: now + 7_200_000, brokerDigest: BROKER }), [], "only records written during the run");
    const bundle = new Map(claims.map((c) => [c.id, c.bytes]));
    const result = { schema: APP_ACCEPTANCE_VERDICT_SCHEMA, tier: HOST_PROMOTION_TIER, runId: RUN, host: "dell", commit: COMMIT, tree: TREE, gate: { path: "x", sealedSha256: SEALED },
      judgeFiles: { ...appJudgeFileHashes() }, judgeFilesAreRunners: true, pass: true, jobClaims: "job-claims", gateSeal: "gate-seal", apps: [{ ...pulse }],
      lines: Object.fromEntries(APP_LINES.map((l) => [l.id, { status: "pass", detail: "" }])), jobs: claims.map((c) => ({ requestId: c.id, claimSha256: c.sha256, reused: true })) };
    const admitted = admitAppAcceptanceResult({ result, readJob: (id) => bundle.get(id), archiveBytes, commit: COMMIT, tree: TREE, pipeline, appJudgeFiles: appJudgeFileHashes(), appConfigBytes: fs.readFileSync(new URL("./app-acceptance.json", import.meta.url)), manifestBytes, sourceBytes });
    assert.deepEqual(admitted.problems, [], "a fully cached Tier 1 run admits on the reused receipts");
    assert.equal(admitted.facts.jobsVerified, 2);
  } finally { fs.rmSync(dir, { recursive: true, force: true }); }
});
