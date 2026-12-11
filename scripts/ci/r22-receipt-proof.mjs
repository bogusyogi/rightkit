// Real signed Go receipt -> RightKit shadow consumers. No fake signer or compiler.
import fs from "node:fs";
import path from "node:path";
import os from "node:os";
import { randomBytes } from "node:crypto";
import { spawn, spawnSync } from "node:child_process";
import assert from "node:assert/strict";
import { verifyConsolidatedNonSuccessJob, verifyConsolidatedQualificationJob } from "../../packages/release/qualification-verify.mjs";
import { verifyConsolidatedGateClaim } from "../../packages/release/gate-release-admission.mjs";
import { verifyConsolidatedPublicationClaim as verifyConsolidatedAppClaim } from "../../packages/release/receipt-signature.mjs";

const gate = path.resolve(process.argv[2]);
const work = fs.mkdtempSync(path.join(os.tmpdir(), "r22-receipt-"));
const repo = path.join(work, "receipt-app"), home = path.join(work, "gate-home");
fs.mkdirSync(path.join(repo, "src"), { recursive: true });
fs.mkdirSync(path.join(home, "owner"), { recursive: true });
const env = { ...process.env, GATE_HOME: home };
const run = (cmd, args, cwd = repo, status = 0) => {
  const r = spawnSync(cmd, args, { cwd, env, encoding: "utf8", windowsHide: true, timeout: 180000, maxBuffer: 8 * 1024 * 1024 });
  if (r.status !== status || r.error) throw new Error(`${cmd} ${args.join(" ")}: ${r.error || r.status}\n${r.stdout}\n${r.stderr}`);
  return r.stdout.trim();
};
const config = { checks: [{ id: "rustfmt", cmd: "cargo fmt --check" }], workspaces: [{ id: "app", dir: ".", reads: ["."], b: ["cargo clippy --release --locked -- -D warnings"], build: ["cargo build --release --locked"] }], fingerprints: ["rustc --version", "cargo --version"], env: [] };
fs.writeFileSync(path.join(home, "owner", "receipt-app.json"), JSON.stringify(config));
fs.writeFileSync(path.join(repo, "Cargo.toml"), '[package]\nname = "receipt-app"\nversion = "0.1.0"\nedition = "2021"\n');
fs.writeFileSync(path.join(repo, "src", "main.rs"), 'fn main() {\n    println!("real receipt");\n}\n');
run("git", ["init", "-q", "-b", "main"]);
run("cargo", ["generate-lockfile", "--offline"]);
run("git", ["add", "."]);
run("git", ["-c", "user.name=Qualification", "-c", "user.email=qualification@example.invalid", "commit", "-qm", "Real Rust receipt witness"]);
const commit = run("git", ["rev-parse", "HEAD"]), tree = run("git", ["rev-parse", "HEAD^{tree}"]);
const pins = { ...JSON.parse(run(gate, ["enrol"])), platform: process.platform };
const inspect = JSON.parse(run(gate, ["_inspect", repo, "--commit", commit]));
assert.ok(!inspect.error && inspect.steps_from);
const expected = { repoKey: inspect.repo_key, policyDigest: inspect.steps_digest, commit, tree, workspace: "app", to: "build", nonce: randomBytes(32).toString("hex"), checkIds: config.checks.map(c => c.id), stepNames: ["b:1", "build:1"] };
const answer = JSON.parse(run(gate, ["ci", repo, "--to", expected.to, "--workspace", expected.workspace, "--commit", commit, "--nonce", expected.nonce, "--json"]));
assert.equal(answer.final, "pass");
assert.equal(answer.jobs.length, 1);
expected.jobId = answer.jobs[0].job;
const receipt = JSON.parse(fs.readFileSync(path.join(home, "jobs", expected.jobId, "result.json"), "utf8"));
const verify = (want, doc = receipt, readClassA = fs.readFileSync) => verifyConsolidatedQualificationJob(doc, { pins, expected: want, readClassA });
const observation = verify(expected);
assert.equal(observation.authority, "shadow");
const claim = { id: receipt.id, publication: receipt.publication };
verifyConsolidatedGateClaim(claim, pins, observation.claimExpectation);
verifyConsolidatedAppClaim(claim, pins, observation.claimExpectation);
assert.throws(() => verify({ ...expected, nonce: randomBytes(32).toString("hex") }));
assert.throws(() => verify({ ...expected, to: "package" }));
assert.throws(() => verify({ ...expected, stepNames: ["build:1"] }));
assert.throws(() => verify(expected, receipt, () => Buffer.from("{}")));
assert.throws(() => verifyConsolidatedGateClaim(claim, pins, { ...observation.claimExpectation, nonce: randomBytes(32).toString("hex") }));
assert.throws(() => verifyConsolidatedAppClaim(claim, pins, { ...observation.claimExpectation, to: "package" }));
console.log(`R2.2 real signed job ${expected.jobId}: full job and both claim consumers verified, six negative witnesses refused; shadow only`);


// Fresh nonce, same commit: the new result must not invalidate the first.
// Use an as-issued receipt and read only its signed path, with no saved bytes.
await new Promise(resolve => setTimeout(resolve, 1100));
const repeat = { ...expected, nonce: randomBytes(32).toString("hex") };
const second = JSON.parse(run(gate, ["ci", repo, "--to", repeat.to, "--workspace", repeat.workspace, "--commit", commit, "--nonce", repeat.nonce, "--json"]));
assert.equal(second.final, "pass");
assert.equal(second.jobs.length, 1);
repeat.jobId = second.jobs[0].job;
assert.notEqual(repeat.jobId, expected.jobId);
const secondReceipt = JSON.parse(fs.readFileSync(path.join(home, "jobs", repeat.jobId, "result.json"), "utf8"));
verify(repeat, secondReceipt);
let retentionFailure;
try {
  verify(expected, receipt, signedPath => {
    assert.equal(signedPath, receipt.provenance.payload.gate.classA);
    return fs.readFileSync(signedPath);
  });
  console.log("First signed receipt still verifies after a second successful request for the same commit");
} catch (error) { retentionFailure = error; }

// A real cancellation has no successful snapshot. Hold the job in the queue
// by running the gate service alone, then cancel it by the returned job ID.
const cancelRequest = { ...expected, nonce: randomBytes(32).toString("hex") };
const gateService = spawn(gate, ["serve"], { cwd: repo, env, stdio: "ignore", windowsHide: true });
try {
  for (let i = 0; i < 80 && !JSON.parse(run(gate, ["status", "--json"])).gate; i++) await new Promise(resolve => setTimeout(resolve, 100));
  assert.equal(JSON.parse(run(gate, ["status", "--json"])).gate, true, "isolated gate service did not start");
  const queued = JSON.parse(run(gate, ["run", repo, "--to", cancelRequest.to, "--workspace", cancelRequest.workspace, "--commit", commit, "--nonce", cancelRequest.nonce, "--json"]));
  assert.equal(queued.status, "queued");
  cancelRequest.jobId = queued.jobs[0].job;
  run(gate, ["cancel", cancelRequest.jobId]);
  const cancelled = JSON.parse(fs.readFileSync(path.join(home, "jobs", cancelRequest.jobId, "result.json"), "utf8"));
  const observed = verifyConsolidatedNonSuccessJob(cancelled, { pins, expected: cancelRequest });
  assert.equal(observed.status, "CANCELLED");
  assert.equal(observed.qualified, false);
  assert.throws(() => verify(cancelRequest, cancelled), /job did not succeed/);
  assert.throws(() => verifyConsolidatedNonSuccessJob({ ...cancelled, outcome: "pass" }, { pins, expected: cancelRequest }));
  console.log("Real cancelled ending authenticated; qualification refused it");
} finally {
  const stopped = new Promise(resolve => gateService.once("exit", resolve));
  if (gateService.exitCode === null && gateService.signalCode === null) {
    gateService.kill();
    await stopped;
  }
}

// A normal Rust type failure passes fmt but fails the sealed Class B check.
fs.writeFileSync(path.join(repo, "src", "main.rs"), 'fn main() {\n    let _: u32 = "compile failure";\n}\n');
run("git", ["-c", "user.name=Qualification", "-c", "user.email=qualification@example.invalid", "commit", "-qam", "Real code failure"]);
const failRequest = { ...expected, commit: run("git", ["rev-parse", "HEAD"]), tree: run("git", ["rev-parse", "HEAD^{tree}"]), nonce: randomBytes(32).toString("hex") };
const failed = JSON.parse(run(gate, ["ci", repo, "--to", failRequest.to, "--workspace", failRequest.workspace, "--commit", failRequest.commit, "--nonce", failRequest.nonce, "--json"], repo, 1));
assert.equal(failed.final, "fail");
failRequest.jobId = failed.jobs[0].job;
const failedReceipt = JSON.parse(fs.readFileSync(path.join(home, "jobs", failRequest.jobId, "result.json"), "utf8"));
const observedFailure = verifyConsolidatedNonSuccessJob(failedReceipt, { pins, expected: failRequest });
assert.equal(observedFailure.outcome, "code-failure");
assert.equal(observedFailure.qualified, false);
assert.throws(() => verify(failRequest, failedReceipt), /job did not succeed/);
console.log("Real failed ending authenticated; qualification refused it");

if (retentionFailure) throw retentionFailure;
