import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { createHash } from "node:crypto";
import { fileURLToPath } from "node:url";
import { spawnSync } from "node:child_process";
import * as admission from "./gate-release-admission.mjs";
import { gateReleaseGuard, main, GATE_PACKAGE } from "./gate-release-admission.mjs";

const sha = (b) => createHash("sha256").update(b).digest("hex");
const COMMIT = "c".repeat(40);
const archive = { sha256: sha(Buffer.from("the packed gate archive")) };

// bogusyogi/rightkit#2242-#2244 (orthic#36 RK-03, PR 4): the signed build receipts are retired. The admission module holds the stored-output
// reader and the one re-export the R22 proof job (scripts/ci/r22-receipt-proof.mjs) imports; nothing reads a receipt.
test("the signed-receipt readers are gone from the admission module; the R22 proof's re-export stays", () => {
  assert.deepEqual(Object.keys(admission).sort(), ["GATE_PACKAGE", "GATE_STORED_STAGES", "admitStoredGateRelease", "declaredWithoutOutputs", "gateAdmissionRecord", "gateAdmissionRefusal", "gateReleaseGuard", "main", "readGateStored", "verifyConsolidatedGateClaim"]);
  assert.equal(typeof admission.verifyConsolidatedGateClaim, "function");
  const source = fs.readFileSync(new URL("./gate-release-admission.mjs", import.meta.url), "utf8");
  for (const gone of ["admitGateRelease", "admitFromFiles", "legacy-contract-receipt", "app-acceptance-admission", "gate-seam", "RK_GATE_CONTRACT_RECEIPT"]) assert.equal(source.includes(gone), false, `${gone} is no longer in gate-release-admission.mjs`);
});


test("the real command and the publication entries: refused by name without an admitting gate reply; no receipt is read", async () => {
  const script = fileURLToPath(new URL("./gate-release-admission.mjs", import.meta.url));
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-adm-"));
  try {
    const env = { ...process.env, LOCALAPPDATA: path.join(dir, "AppData", "Local"), HOME: dir, USERPROFILE: dir }; delete env.RK_GATE; // an empty RustRight folder: no gate to ask, so nothing here may start the installed one
    const run = (...args) => { const r = spawnSync(process.execPath, [script, ...args], { encoding: "utf8", timeout: 60000, windowsHide: true, env }); return { code: r.status, text: `${r.stdout}${r.stderr}` }; };
    const none = run(); assert.equal(none.code, 1); assert.match(none.text, /--archive .* is required/); assert.match(none.text, /--commit <40-hex release commit> is required/);
    assert.doesNotMatch(none.text, /--receipt/);
    assert.equal(run("--nope").code, 64);
    for (const gone of ["--receipt", "--pipeline", "--repo-root", "--go-gate"]) { const r = run(gone, "x"); assert.equal(r.code, 64); assert.match(r.text, new RegExp(`unknown option ${gone}`)); }
    const archiveFile = path.join(dir, "pkg.tgz"); fs.writeFileSync(archiveFile, "other bytes");
    const recFile = path.join(dir, "admission.json");
    const refused = run("--archive", archiveFile, "--commit", COMMIT, "--repo", dir, "--record", recFile);
    assert.equal(refused.code, 1); assert.match(refused.text, /gate-release-admission REFUSED/); assert.match(refused.text, /the RustRight gate is not installed on this host/);
    assert.equal(fs.existsSync(recFile), false, "a refused admission writes no record");
  } finally { fs.rmSync(dir, { recursive: true, force: true }); }

  assert.equal(GATE_PACKAGE, "@rightkit/release");
  let asked = 0; const never = () => { asked += 1; return { ok: false, problems: ["x"] }; };
  assert.deepEqual(gateReleaseGuard({ name: "@rightkit/theme", archiveFile: "/p/t.tgz", commit: COMMIT, env: {}, admit: never }), { required: false }); assert.equal(asked, 0);
  const seen = [];
  assert.throws(() => gateReleaseGuard({ name: GATE_PACKAGE, archiveFile: "/p/r.tgz", commit: COMMIT, repo: "/r", env: {}, admit: (a) => { seen.push(a); return { ok: false, problems: ["the archive is not in the gate's stored output"] }; } }), /is not published without the gate's own stored output for this exact archive \(GATE-CONTRACT NN31\): the gate does not admit it \(1 problem\(s\)\): the archive is not in the gate's stored output/);
  assert.deepEqual(seen[0], { archiveFile: "/p/r.tgz", commit: COMMIT, repo: "/r", workspace: null, version: null, env: {} });
  assert.deepEqual(gateReleaseGuard({ name: GATE_PACKAGE, archiveFile: "/p/r.tgz", commit: COMMIT, env: {}, admit: () => ({ ok: true, problems: [], facts: { host: "dell" } }) }), { required: true, facts: { host: "dell" } });

  const src = (rel) => fs.readFileSync(new URL(rel, import.meta.url), "utf8");
  const upload = src("../../scripts/ci/upload.mjs");
  const guardAt = upload.indexOf("const refusal = gateAdmissionProblem({ unit, commit: manifest.commit, env });");
  assert.ok(guardAt > 0, "scripts/ci/upload.mjs requires the admission record for the sealed unit");
  assert.doesNotMatch(upload, /from "\.\.\/\.\.\/packages\//); assert.doesNotMatch(upload, /import\("\.\.\/\.\.\/packages\//);
  assert.ok(guardAt < upload.indexOf('if (dryRun) { log(`dry run: would run npm'), "before the dry-run branch"); assert.ok(guardAt < upload.indexOf('const result = spawn("npm", args,'), "before npm is started");
  const local = src("./publish-local-npm.mjs");
  const localAt = local.indexOf("gateReleaseGuard({ name: o.pkg, archiveFile: tgzFile, commit, repo: o.repo, workspace: RELEASE_PACKAGE_WORKSPACE, version");
  const firstPublish = local.indexOf('tool("npm", [...publishArgs');
  assert.ok(localAt > 0 && firstPublish > 0 && localAt < local.indexOf("const token = readToken();") && localAt < firstPublish, "publish-local-npm.mjs calls the guard on the file it publishes (packed or --archive) before the token and before npm, on the Mac and on Windows");
});

test("the upload entry reads an admission record: required for the gate package, bound to the exact sealed unit", async () => {
  const { gateAdmissionProblem, GATE_ADMISSION_RECORD_ENV, GATE_ADMISSION_RECORD_SCHEMA } = await import("../../scripts/ci/upload.mjs");
  const unit = { name: "@rightkit/release", version: "0.6.58", sha256: archive.sha256 };
  const record = (over = {}) => JSON.stringify({ schema: GATE_ADMISSION_RECORD_SCHEMA, ok: true, unit: unit.name, version: unit.version, archiveSha256: unit.sha256, commit: COMMIT, host: "dell", ...over });
  const check = (text, u = unit, env = { [GATE_ADMISSION_RECORD_ENV]: "/t/admission.json" }) => gateAdmissionProblem({ unit: u, commit: COMMIT, env, readFile: () => { if (text === null) throw Object.assign(new Error("absent"), { code: "ENOENT" }); return text; } });
  assert.equal(gateAdmissionProblem({ unit: { name: "@rightkit/theme", version: "1.0.0", sha256: "0".repeat(64) }, commit: COMMIT, env: {}, readFile: () => { throw new Error("must not read"); } }), null);
  assert.equal(check(record()), null);
  // The record the command itself writes is one the uploader accepts.
  const written = fs.mkdtempSync(path.join(os.tmpdir(), "rk-adm-record-"));
  try {
    const recFile = path.join(written, "admission.json");
    const facts = { host: "dell", version: unit.version, archiveSha256: unit.sha256, commit: COMMIT, to: "package", workspace: "root", step: "pack", rel: "release.tgz", storedFile: "/gate/artifacts/k/release.tgz", tree: null };
    assert.equal(main(["--archive", "/p/r.tgz", "--commit", COMMIT, "--record", recFile], { out: () => {}, env: {}, admit: () => ({ ok: true, problems: [], facts }) }), 0);
    assert.equal(check(fs.readFileSync(recFile, "utf8")), null);
  } finally { fs.rmSync(written, { recursive: true, force: true }); }
  assert.match(check(record(), unit, {}), /is not uploaded without a passing contract-test admission .* names no admission record/);
  assert.match(check(null), /cannot be read \(ENOENT\)/); assert.match(check("not json"), /cannot be read/);
  assert.match(check(record({ ok: false })), /not a passing rightkit\.gate-release-admission\/1/); assert.match(check(record({ schema: "other/1" })), /not a passing/);
  assert.match(check(record({ archiveSha256: "9".repeat(64) })), /is for the archive 9{64}, the sealed archive is/);
  assert.match(check(record({ version: "0.6.57" })), /is for @rightkit\/release@0\.6\.57, the sealed unit is @rightkit\/release@0\.6\.58/);
  assert.match(check(record({ commit: "d".repeat(40) })), /is for commit d{40}, the sealed commit is c{40}/);
});

test("a maintainer waiver admits only the exact gate version and commit it names, with an issue (bogusyogi/rightkit#2051)", async () => {
  const { gateAdmissionProblem, GATE_ADMISSION_WAIVER_ENV } = await import("../../scripts/ci/upload.mjs");
  const unit = { name: "@rightkit/release", version: "0.6.97", sha256: "0".repeat(64) };
  const issue = "https://github.com/bogusyogi/rightkit/issues/2051";
  const check = (waiver) => gateAdmissionProblem({ unit, commit: COMMIT, env: { [GATE_ADMISSION_WAIVER_ENV]: waiver }, readFile: () => { throw new Error("must not read"); } });
  assert.equal(check(`@rightkit/release@0.6.97 ${COMMIT} ${issue}`), null);
  assert.match(check(`@rightkit/release@0.6.96 ${COMMIT} ${issue}`), /does not name @rightkit\/release@0\.6\.97/);
  assert.match(check(`@rightkit/release@0.6.97 ${"d".repeat(40)} ${issue}`), /does not name/);
  assert.match(check(`@rightkit/release@0.6.97 ${COMMIT}`), /does not name/);
  assert.match(check(`@rightkit/release@0.6.97 ${COMMIT} https://example.com/x`), /does not name/);
  assert.match(gateAdmissionProblem({ unit, commit: COMMIT, env: { [GATE_ADMISSION_WAIVER_ENV]: "  " } }), /names no admission record/);
});
