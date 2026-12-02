import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { after, test } from "node:test";
import { buildPrebuiltInput, compileEvidence, journeysStepRefusal, parseBuildPlan, prepareJourneyInput, PREBUILT_SCHEMA } from "./qa-journeys-prebuilt.mjs";
import { journeyReceiptEntries } from "./step1c.mjs";

const made = [];
after(() => { for (const dir of made) fs.rmSync(dir, { recursive: true, force: true }); });
const tmp = () => { const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-prebuilt-")); made.push(dir); return dir; };
const sha = (bytes) => createHash("sha256").update(bytes).digest("hex");
const COMMIT = "a".repeat(40);

function fixture() {
  const dir = tmp();
  const binary = path.join(dir, "demo-e2e.exe");
  fs.writeFileSync(binary, "journey bytes");
  const journeyBinaries = journeyReceiptEntries([{ path: binary, package: "demo-e2e", target: "journeys" }]);
  const receipt = { schema: "rightkit.gate-receipt/1", commit: COMMIT, app: ".", stages: { compile: { ok: true, direct: { requestId: "3f2c8d1e-0000-4000-8000-000000000001", exit: 0 }, journeyBinaries } } };
  const plan = { schema: "rightkit.journeys.build-plan/1", name: "journeys", command: ["rustright", "cargo", "test", "-p", "demo-e2e", "--no-run", "--message-format=json"], cwd: dir, artifacts: [{ role: "adapter", marker: "not_applicable", cargo_target: "journeys", cargo_package: "demo-e2e", executable: null }] };
  return { dir, binary, receipt, plan };
}

test("the compile stage records each journey binary's package and target beside its path and sha256", () => {
  const { binary, receipt } = fixture();
  assert.deepEqual(receipt.stages.compile.journeyBinaries, [{ path: binary, sha256: sha("journey bytes"), ran: false, package: "demo-e2e", target: "journeys" }]);
  assert.deepEqual(journeyReceiptEntries(["x-not-there"]), [{ path: "x-not-there", sha256: null, ran: false }]);
});

test("QA takes only a passing compile stage of this commit that recorded journey binaries and a request id", () => {
  const { receipt } = fixture();
  assert.equal(compileEvidence(receipt, { commit: COMMIT }).problem, undefined);
  assert.match(compileEvidence(null, { commit: COMMIT }).problem, /no gate receipt/);
  assert.match(compileEvidence(receipt, { commit: "b".repeat(40) }).problem, /no gate receipt/);
  assert.match(compileEvidence({ ...receipt, stages: { compile: { ...receipt.stages.compile, ok: false } } }, { commit: COMMIT }).problem, /did not pass/);
  assert.match(compileEvidence({ ...receipt, stages: { compile: { ok: true, direct: { requestId: "x" }, journeyBinaries: [] } } }, { commit: COMMIT }).problem, /GC-I10/);
  assert.match(compileEvidence({ ...receipt, stages: { compile: { ...receipt.stages.compile, direct: {} } } }, { commit: COMMIT }).problem, /request id/);
});

test("the listing names the recorded binary and the attestation binds listing, command, request and output hash", () => {
  const { receipt, plan, binary } = fixture();
  const { listing, attestation } = buildPrebuiltInput({ compile: receipt.stages.compile, plan });
  const rows = listing.trim().split("\n").map((line) => JSON.parse(line));
  assert.equal(rows[0].reason, "compiler-artifact");
  assert.equal(rows[0].executable, binary);
  assert.equal(rows[0].target.name, "journeys");
  assert.deepEqual(rows[1], { reason: "build-finished", success: true });
  assert.equal(attestation.schema, PREBUILT_SCHEMA);
  assert.equal(attestation.request_id, receipt.stages.compile.direct.requestId);
  assert.equal(attestation.listing_sha256, sha(Buffer.from(listing)));
  assert.deepEqual(attestation.command, ["cargo", "test", "-p", "demo-e2e", "--no-run", "--message-format=json"]);
  assert.deepEqual(attestation.outputs, [{ path: binary, sha256: sha("journey bytes") }]);
  assert.deepEqual(Object.keys(attestation).sort(), ["command", "listing_sha256", "outputs", "request_id", "request_sha256", "schema"]);
});

test("a changed binary, a role the compile stage did not record and an empty plan are refused", () => {
  const { receipt, plan, binary } = fixture();
  fs.writeFileSync(binary, "tampered");
  assert.throws(() => buildPrebuiltInput({ compile: receipt.stages.compile, plan }), /changed since the compile stage/);
  fs.writeFileSync(binary, "journey bytes");
  assert.throws(() => buildPrebuiltInput({ compile: receipt.stages.compile, plan: { ...plan, artifacts: [{ role: "app", cargo_package: "demo-app", marker: "required" }] } }), /matches 0 journey binaries/);
  assert.throws(() => buildPrebuiltInput({ compile: receipt.stages.compile, plan: { ...plan, artifacts: [{ role: "x", marker: "required" }] } }), /matches 0 journey binaries/);
  assert.throws(() => buildPrebuiltInput({ compile: receipt.stages.compile, plan: { ...plan, artifacts: [] } }), /empty journey set/);
});

test("a journeys step may not name the listing, attestation or plan flag", () => {
  assert.equal(journeysStepRefusal(["--id", "J-001"]), null);
  for (const flag of ["--from-cargo-json", "--prebuilt-attestation", "--print-build-plan"]) assert.match(journeysStepRefusal([flag, "x"]), /the release QA stage's own/);
  assert.match(journeysStepRefusal(["--from-cargo-json=x"]), /own/);
});

test("the build plan must be the runner's document", () => {
  assert.throws(() => parseBuildPlan({ status: 2, stderr: "boom" }), /exited 2/);
  assert.throws(() => parseBuildPlan({ status: 0, stdout: "not json" }), /no build plan/);
  assert.throws(() => parseBuildPlan({ status: 0, stdout: JSON.stringify({ schema: "other" }) }), /not a rightkit\.journeys\.build-plan\/1/);
});

test("prepareJourneyInput asks the runner for its plan, writes the input and hands back the prebuilt flags; cleanup removes the files", () => {
  const { receipt, plan, dir } = fixture();
  const calls = [];
  const spawn = (file, args) => { calls.push(args); return { status: 0, stdout: `${JSON.stringify(plan)}\n` }; };
  const out = prepareJourneyInput({ runnerFile: "rightkit-qa", runCwd: dir, args: ["--id", "J-001"], env: {}, commonDir: dir, commit: COMMIT, app: ".", dir: path.join(dir, "in"), spawn, read: () => receipt });
  assert.deepEqual(calls[0], ["journeys", "run", "--root", dir, "--id", "J-001", "--print-build-plan"]);
  assert.deepEqual(out.args.slice(0, 6), ["journeys", "run", "--root", dir, "--id", "J-001"]);
  const listing = out.args[out.args.indexOf("--from-cargo-json") + 1];
  const attestation = out.args[out.args.indexOf("--prebuilt-attestation") + 1];
  assert.equal(sha(fs.readFileSync(listing)), JSON.parse(fs.readFileSync(attestation, "utf8")).listing_sha256);
  out.cleanup();
  assert.equal(fs.existsSync(listing) || fs.existsSync(attestation), false);
  assert.throws(() => prepareJourneyInput({ runnerFile: "r", runCwd: dir, args: ["--print-build-plan"], env: {}, commonDir: dir, commit: COMMIT, app: ".", dir, spawn, read: () => receipt }), /own/);
  assert.throws(() => prepareJourneyInput({ runnerFile: "r", runCwd: dir, args: [], env: {}, commonDir: dir, commit: COMMIT, app: ".", dir, spawn, read: () => null }), /no gate receipt/);
});
