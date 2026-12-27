import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import { LEG_HOST, runLeg, manifestFor, cellOf, CRLF_DOC } from "./rk-release-canary-leg-fixtures.mjs";

test("runLeg: a hanging doctor is killed at the cell limit and reported as a timeout, after one retry", async (t) => {
  const { manifest, bundle } = manifestFor(t, { slow: "hang" }, { hang: true });
  const receipt = await runLeg(manifest, { manifestDir: bundle });
  for (const side of ["baseline", "candidate"]) {
    const c = cellOf(receipt, "slow", side);
    assert.equal(c.status, "timeout");
    assert.equal(c.attempts, 2);
  }
});

test("runLeg: a pin the live checkout does not stand at is reported, not refused; a missing checkout is infrastructure; a spent budget stops starting cells", async (t) => {
  const moved = manifestFor(t, { gone: "pass" });
  moved.manifest.repos["repo-gone"].sha = "e".repeat(40);
  const r1 = await runLeg(moved.manifest, { manifestDir: moved.bundle });
  assert.equal(cellOf(r1, "gone", "candidate").status, "pass");
  assert.equal(cellOf(r1, "gone", "candidate").headMatchesPin, false);
  assert.equal(cellOf(r1, "gone", "candidate").pinned, "e".repeat(40));
  const absent = manifestFor(t, { nowhere: "pass" });
  fs.rmSync(path.join(absent.manifest.hosts[LEG_HOST].workspaceRoot, "repo-nowhere"), { recursive: true, force: true });
  const r0 = await runLeg(absent.manifest, { manifestDir: absent.bundle });
  assert.equal(cellOf(r0, "nowhere", "candidate").status, "infra");
  assert.match(cellOf(r0, "nowhere", "candidate").detail, /not a git checkout/);
  const spent = manifestFor(t, { late: "pass" });
  let clock = 0;
  const r2 = await runLeg(spent.manifest, { manifestDir: spent.bundle, now: () => (clock += 10 * 60_000) });
  assert.equal(cellOf(r2, "late", "candidate").status, "budget");
});

test("runLeg: each cell records whether the checkout has no node_modules", async (t) => {
  const { manifest, bundle } = manifestFor(t, { clean: "pass" });
  const receipt = await runLeg(manifest, { manifestDir: bundle });
  assert.equal(cellOf(receipt, "clean", "candidate").noNodeModules, true);
});

test("runLeg: a doctor write to a tolerated CRLF blob flips treeChanged (hashed around the doctor); an untouched one does not", async (t) => {
  const { manifest, bundle } = manifestFor(t, { crlf: "touchdoc", quiet: "pass" }, {
    candidateBody: 'if (mode === "touchdoc") fs.writeFileSync("doc.md", "changed\\r\\n");',
    files: CRLF_DOC, attributes: "*.md text\n",
  });
  const receipt = await runLeg(manifest, { manifestDir: bundle });
  const touched = cellOf(receipt, "crlf", "candidate");
  assert.equal(touched.status, "pass");
  assert.equal(touched.treeChanged, true);
  assert.deepEqual(touched.unnormalizedBlobs, ["sub/doc.md"]);
  assert.ok(touched.treeDelta.some((l) => /^[-+]hash sub\/doc\.md /.test(l)), touched.treeDelta.join(";"));
  assert.equal(cellOf(receipt, "crlf", "baseline").treeChanged, false);
  assert.equal(cellOf(receipt, "quiet", "candidate").treeChanged, false);
  assert.deepEqual(cellOf(receipt, "quiet", "candidate").unnormalizedBlobs, ["sub/doc.md"]);
});

test("runLeg: a crash or fail carries its broker admission code; a clean cell carries none", async (t) => {
  const { manifest, bundle } = manifestFor(t, { refused: "admit", clean: "pass" }, {
    candidateBody: 'if (mode === "admit") { console.error("Error: cargo metadata: RK_NOT_PRIMARY_CHECKOUT: <path>"); process.exit(1); }',
  });
  const receipt = await runLeg(manifest, { manifestDir: bundle });
  const refused = cellOf(receipt, "refused", "candidate");
  assert.equal(refused.status, "crash");
  assert.equal(refused.admissionCode, "RK_NOT_PRIMARY_CHECKOUT");
  assert.equal(cellOf(receipt, "refused", "baseline").status, "pass");
  assert.equal(cellOf(receipt, "refused", "baseline").admissionCode, null);
  assert.equal(cellOf(receipt, "clean", "candidate").admissionCode, null);
  assert.equal(receipt.admissionRefused, null, "the probe did not run here, so no leg refusal is recorded");
});

test("runLeg: deleting or chmod +x on a tolerated CRLF blob flips treeChanged", { skip: process.platform === "win32" && "no execute bit on Windows" }, async (t) => {
  const { manifest, bundle } = manifestFor(t, { chmoddoc: "chmoddoc", rmdoc: "rmdoc" }, {
    candidateBody: 'if (mode === "chmoddoc") fs.chmodSync("doc.md", 0o755); if (mode === "rmdoc") fs.rmSync("doc.md");',
    files: CRLF_DOC, attributes: "*.md text\n",
  });
  const receipt = await runLeg(manifest, { manifestDir: bundle });
  for (const id of ["chmoddoc", "rmdoc"]) {
    assert.equal(cellOf(receipt, id, "candidate").treeChanged, true, id);
    assert.equal(cellOf(receipt, id, "baseline").treeChanged, false, id);
  }
});
