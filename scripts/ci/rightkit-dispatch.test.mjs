import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import * as dispatch from "./rightkit-dispatch.mjs";

const { dispatchInputs, parseArgs, main, matchingRuns, listRuns, WORKFLOWS } = dispatch;
const sha = "a".repeat(40);
const tree = "b".repeat(40);
const REQUEST = "job-1";
const source = fs.readFileSync(new URL("./rightkit-dispatch.mjs", import.meta.url), "utf8");
const qualification = { schema: "rightkit.unit-qualification/1", commit: sha, tree, unit: { kind: "cargo", name: "rightkit-decimal", version: "1.2.3" }, stages: {}, artifactSha256: "c".repeat(64) };
const args = ["--workflow", "publish", "--registry", "crates", "--unit", "rightkit-decimal", "--sha", sha, "--qualification", "/q.json"];

test("S33: the dispatcher dispatches and publishes only: no claim refs, no verifier digests, no CI route", () => {
  assert.doesNotMatch(source, /rightkit-claims|reserveClaim|claimKey|claimIdentity|claimDigest|CLAIM_SCHEMA/);
  assert.doesNotMatch(source, /_SHA256|CI_VERIFIER_DIGESTS|ADMISSION_DEPENDENCIES|requireCiProof/);
  for (const name of ["claimIdentity", "claimKey", "reserveClaim", "readClaim", "CLAIM_SCHEMA"]) assert.equal(dispatch[name], undefined, name);
  assert.equal(fs.existsSync(new URL("./dispatch-claim.mjs", import.meta.url)), false);
  assert.deepEqual(Object.keys(WORKFLOWS), ["publish"]);
  assert.throws(() => parseArgs(["--workflow", "ci", "--sha", sha]), /--workflow must be publish/);
});

test("publish arguments and inputs: one unit, the qualification receipt and the allow-sets", () => {
  const opts = parseArgs(args);
  assert.throws(() => parseArgs(args.slice(0, -2)), /--qualification/);
  assert.throws(() => parseArgs([...args, "--ci-proof", "/p"]), /unknown argument/);
  const inputs = dispatchInputs(opts, REQUEST, qualification);
  assert.equal(inputs.request_id, REQUEST);
  assert.equal(inputs.expected_sha, sha);
  assert.equal(inputs.units, "rightkit-decimal");
  assert.equal(JSON.parse(inputs.qualification).tree, tree);
  assert.throws(() => dispatchInputs(opts, REQUEST, null), /qualification receipt/);
});

// A scripted `gh`: records every call and answers by endpoint.
function fakeGh({ mainSha = sha, runs = [], post = { ok: true, stdout: "" } } = {}) {
  const calls = [];
  const gh = (a) => {
    calls.push(a);
    const joined = a.join(" ");
    if (joined.includes("commits/main")) return { ok: true, stdout: mainSha };
    if (joined.includes(`git/commits/${sha}`)) return { ok: true, stdout: JSON.stringify({ sha, tree: { sha: tree } }) };
    if (a.includes("POST")) return post;
    if (joined.includes("actions/runs?")) return { ok: true, stdout: JSON.stringify({ workflow_runs: runs, total_count: runs.length }) };
    return { ok: false, stdout: "" };
  };
  return { gh, calls };
}
const run = (over = {}) => ({ id: 77, run_attempt: 1, head_sha: sha, event: "workflow_dispatch", path: ".github/workflows/publish.yml", display_title: `publish ${REQUEST}`, html_url: "https://example.test/run/77", ...over });
async function dispatched(g, over = {}) {
  const lines = []; const errors = [];
  let clock = 0;
  const code = await main(args, { gh: g.gh, env: { RUSTRIGHT_JOB_ID: REQUEST }, admission: async () => {}, readQualification: () => qualification, now: () => (clock += 1000), sleep: async () => {}, stdout: (l) => lines.push(l), stderr: (l) => errors.push(l), ...over });
  return { code, lines, errors };
}

test("a dispatch is one POST with no claim ref touched, and the run found by its request id is reported", async () => {
  const g = fakeGh({ runs: [run()] });
  const r = await dispatched(g);
  assert.equal(r.code, 0, r.errors.join("\n"));
  assert.equal(g.calls.filter((c) => c.includes("POST")).length, 1);
  assert.ok(!g.calls.some((c) => c.join(" ").includes("git/refs") || c.join(" ").includes("rightkit-claims")), "no claim namespace is read or written");
  const record = JSON.parse(r.lines.at(-1));
  assert.equal(record.runId, 77);
  assert.equal(record.workflow, "publish.yml");
});

test("refusals send nothing: main moved, a tree that is not the receipt's, a missing request id", async () => {
  const moved = fakeGh({ mainSha: "d".repeat(40) });
  assert.equal((await dispatched(moved)).code, 2);
  assert.equal(moved.calls.filter((c) => c.includes("POST")).length, 0);
  const other = fakeGh();
  const wrongTree = await dispatched(other, { readQualification: () => ({ ...qualification, tree: "e".repeat(40) }) });
  assert.equal(wrongTree.code, 2);
  assert.match(wrongTree.errors.join(" "), /tree-mismatch/);
  assert.equal(other.calls.filter((c) => c.includes("POST")).length, 0);
  assert.equal((await dispatched(fakeGh(), { env: {} })).code, 2);
  assert.equal((await dispatched(fakeGh(), { admission: async () => { throw new Error("no receipt"); } })).code, 2);
});

test("a dispatch whose run is not visible is pending and exit 2, an unconfirmed POST is 3, and neither is sent again; two runs are ambiguous", async () => {
  const none = fakeGh({ runs: [] });
  const pending = await dispatched(none);
  assert.equal(pending.code, 2);
  assert.equal(JSON.parse(pending.lines.at(-1)).pending, true);
  assert.equal(none.calls.filter((c) => c.includes("POST")).length, 1);
  const unconfirmed = fakeGh({ runs: [], post: { ok: false, stdout: "" } });
  assert.equal((await dispatched(unconfirmed)).code, 3);
  assert.equal(unconfirmed.calls.filter((c) => c.includes("POST")).length, 1);
  assert.equal((await dispatched(fakeGh({ runs: [run(), run({ id: 78 })] }))).code, 2);
});

test("runs are matched by workflow file, commit, event and the request id as a whole token", () => {
  const want = { workflow: "publish", sha, requestId: REQUEST };
  assert.equal(matchingRuns([run(), run({ display_title: `publish ${REQUEST}9` }), run({ head_sha: "f".repeat(40) }), run({ event: "push" }), run({ path: ".github/workflows/ci.yml" })], want).length, 1);
  const gh = () => ({ ok: true, stdout: JSON.stringify({ workflow_runs: [run()], total_count: 1 }) });
  assert.deepEqual(listRuns({ gh, env: {}, repo: "o/r", sha }), { ok: true, complete: true, runs: [run()] });
});
