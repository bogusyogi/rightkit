// Publication guard (reviewed-candidate.mjs prepareQualified) on synthetic GitHub data. Every refusal here is judged before any
// archive is unpacked, so no archive tool, candidate command or uploader runs. The refusal is an untyped Error (requireThat), so
// these assert the rejection and its fixed reason text.
import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { createHash } from "node:crypto";
import { prepareQualified } from "./reviewed-candidate.mjs";

const sourceSha = "1".repeat(40), repository = "bogusyogi/rightkit";
const bytes = Buffer.from("synthetic packed artifact");

function fixture(t) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "rk-qualified-source-"));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const repo = { id: 99, full_name: repository, default_branch: "main" };
  const workflow = { id: 77, path: ".github/workflows/publish.yml", state: "active" };
  const source = { id: 123, run_attempt: 1, workflow_id: 77, path: workflow.path, repository: repo, head_repository: repo, event: "workflow_dispatch", head_branch: "main", head_sha: sourceSha, status: "completed", conclusion: "success" };
  const jobs = ["guard", "plan", "pack", "verify (xcode-27, npm)", "verify (windows-2025, npm)", "qualified"].map((name, index) => ({ id: 200 + index, name, run_id: 123, run_attempt: 1, head_sha: sourceSha, status: "completed", conclusion: "success" }));
  const artifacts = [{ id: 100, name: "publish-packed", expired: false, digest: `sha256:${createHash("sha256").update(bytes).digest("hex")}`, workflow_run: { id: 123, head_sha: sourceSha, head_branch: "main", repository_id: 99, head_repository_id: 99 } }];
  const env = { GITHUB_ACTIONS: "true", GITHUB_REPOSITORY: repository, GITHUB_REF: "refs/heads/main", GITHUB_SHA: sourceSha, GITHUB_TOKEN: "synthetic-read-token", RUNNER_TEMP: root, GITHUB_WORKFLOW_REF: `${repository}/.github/workflows/publish-direct.yml@refs/heads/main`, PUBLISH_QUALIFIED_RUN_ID: "123", PUBLISH_QUALIFIED_RUN_ATTEMPT: "1", PUBLISH_QUALIFIED_SHA: sourceSha };
  const state = { source, jobs, artifacts, env, comparison: { status: "identical" }, substituteZip: false, commands: [] };
  const fetchImpl = async (url) => {
    const route = new URL(url).pathname + new URL(url).search;
    const prefix = `/repos/${repository}`;
    if (route === `${prefix}/actions/artifacts/100/zip`) return new Response(state.substituteZip ? Buffer.concat([bytes, Buffer.from("changed")]) : bytes);
    let data;
    if (route === prefix) data = repo;
    else if (route === `${prefix}/actions/runs/123/attempts/1`) data = source;
    else if (route === `${prefix}/actions/workflows/publish.yml`) data = workflow;
    else if (route === `${prefix}/actions/runs/123/attempts/1/jobs?per_page=100`) data = { jobs, total_count: jobs.length };
    else if (route === `${prefix}/compare/${sourceSha}...${env.GITHUB_SHA}`) data = state.comparison;
    else if (route === `${prefix}/actions/runs/123/artifacts?per_page=100&page=1`) data = { total_count: artifacts.length, artifacts };
    else throw new Error(`unexpected fixture request ${route}`);
    return new Response(JSON.stringify(data));
  };
  const spawn = (command, args) => { state.commands.push([command, ...args]); throw new Error(`unexpected execution: ${command}`); };
  state.prepare = () => prepareQualified({ env, fetchImpl, spawn });
  return state;
}

async function refuses(t, change, why) {
  const f = fixture(t);
  change(f);
  await assert.rejects(f.prepare(), why);
  assert.deepEqual(f.commands, []);
}

test("prepareQualified refuses a qualified candidate built from another commit than the one being published", (t) =>
  refuses(t, (f) => { f.artifacts[0].workflow_run.head_sha = "9".repeat(40); }, /packed artifact must exist exactly once in run 123 at 1{40}/));

test("prepareQualified refuses a qualified candidate from a foreign repository", (t) =>
  refuses(t, (f) => { f.artifacts[0].workflow_run.repository_id = 424242; f.artifacts[0].workflow_run.head_repository_id = 424242; }, /packed artifact must exist exactly once in run 123 at 1{40}/));

// Reaching the digest check also shows the unchanged fixture passes every guard before it.
test("prepareQualified refuses a ZIP substituted after qualification (its content hash differs from the run's digest)", (t) =>
  refuses(t, (f) => { f.substituteZip = true; }, /packed downloaded ZIP digest mismatch/));

test("a qualified commit that is an ancestor of the publishing main commit passes the provenance guards", (t) =>
  refuses(t, (f) => { f.env.GITHUB_SHA = "6".repeat(40); f.comparison = { status: "ahead", merge_base_commit: { sha: sourceSha } }; f.substituteZip = true; }, /packed downloaded ZIP digest mismatch/));

test("prepareQualified rejects stale, foreign, missing, failed and skipped qualification runs", async (t) => {
  for (const [name, change, why] of [
    ["failed native job", (f) => { f.jobs[3].conclusion = "failure"; }, /both native verify jobs must succeed/],
    ["skipped native job", (f) => { f.jobs[4].conclusion = "skipped"; }, /both native verify jobs must succeed/],
    ["failed pack job", (f) => { f.jobs[2].conclusion = "failure"; }, /pack did not succeed/],
    ["mixed attempt", (f) => { f.jobs[1].run_attempt = 2; }, /job provenance/],
    ["foreign repository", (f) => { f.source.head_repository = { id: 42, full_name: "fork/rightkit" }; }, /foreign source/],
    ["wrong source SHA", (f) => { f.source.head_sha = "a".repeat(40); }, /event\/ref\/SHA/],
    ["candidate branch", (f) => { f.source.head_branch = "codex/candidate"; }, /event\/ref\/SHA/],
    ["unmerged or rebased candidate", (f) => { f.env.GITHUB_SHA = "6".repeat(40); f.comparison = { status: "diverged", merge_base_commit: { sha: "7".repeat(40) } }; }, /descendant/],
    ["missing packed artifact", (f) => { f.artifacts.length = 0; }, /packed artifact must exist exactly once/],
  ]) await t.test(name, (sub) => refuses(sub, change, why));
});
