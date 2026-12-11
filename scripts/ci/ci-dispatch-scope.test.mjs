import test from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { claimIdentity, claimKey, dispatchInputs, main, parseArgs } from "./rightkit-dispatch.mjs";

const sha = "a".repeat(40);
const tree = "b".repeat(40);

test("CI dispatch names the commit and tree it must run, carries nothing signed, and only the named fixture", () => {
  assert.throws(() => parseArgs(["--workflow", "ci"]));
  const opts = parseArgs(["--workflow", "ci", "--sha", sha]);
  assert.deepEqual(dispatchInputs(opts, "job-1", null, tree), {
    request_id: "job-1", expected_sha: sha, expected_tree: tree, units: "rust:rightkit-decimal",
  });
  assert.throws(() => dispatchInputs(opts, "job-1", null, null), /expected_tree/);
  assert.throws(() => dispatchInputs(opts, "job-1", null, "not-a-tree"), /expected_tree/);
  assert.throws(() => parseArgs(["--workflow", "ci", "--sha", sha, "--unit", "other"]));
  assert.throws(() => parseArgs(["--workflow", "ci", "--sha", sha, "--ci-proof", "/proof.json"]), /unknown argument --ci-proof/);
});

test("CI claim keys distinguish admitted scopes without changing publication keys", () => {
  const identity = (scope) => claimIdentity({ repo: "bogusyogi/rightkit", workflow: "ci.yml", sha, tree, registry: "ci", unit: scope, version: sha });
  assert.notEqual(claimKey(identity("1".repeat(64))), claimKey(identity("2".repeat(64))));
  assert.equal(claimKey(identity("1".repeat(64))), claimKey(identity("1".repeat(64))));
});

test("a dispatch carrying only the gate's three inputs resolves to the named fixture scope", () => {
  const root = fileURLToPath(new URL("../..", import.meta.url));
  const git = (...args) => spawnSync("git", args, { cwd: root, encoding: "utf8" }).stdout.trim();
  const head = git("rev-parse", "HEAD");
  const env = {
    ...process.env, GITHUB_EVENT_NAME: "workflow_dispatch", GITHUB_REPOSITORY: "bogusyogi/rightkit", GITHUB_SHA: head,
    RK_EXPECTED_SHA: head, RK_EXPECTED_TREE: git("rev-parse", "HEAD^{tree}"), RK_REQUEST_ID: "job-1",
    RK_UNITS: "", RK_UNITS_FILE: "", RK_ALL_UNITS_EXCEPTION: "",
  };
  const run = (extra) => spawnSync(process.execPath, ["scripts/ci/ci-plan.mjs", "--verify-admission"], { cwd: root, encoding: "utf8", env: { ...env, ...extra } });
  const bare = run({});
  assert.equal(bare.status, 0, bare.stderr);
  assert.equal(run({ RK_UNITS: "rust:rightkit-decimal" }).status, 0);
  assert.notEqual(run({ RK_UNITS: "rust:other" }).status, 0);
});

test("the adapter never starts CI itself: --workflow ci is refused before anything is claimed or sent (CI starts only through gate ci)", async () => {
  const lines = [];
  const code = await main(["--workflow", "ci", "--sha", sha], { env: { RUSTRIGHT_JOB_ID: "job-1" }, gh: () => { throw new Error("gh must not run"); }, stderr: (l) => lines.push(l), stdout: () => {} });
  assert.equal(code, 2);
  assert.match(lines.join("\n"), /CI starts only through `gate ci <repo> --to ci`/);
});
