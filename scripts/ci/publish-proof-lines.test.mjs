import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import { main, proveCrate, proveCrates, WORKFLOW } from "./publish-proof.mjs";
import { commit, git, repo } from "./fixture-repo.mjs";

// Behaviour behind the lines of publish-proof.mjs that the mutation run found unobserved: a git that fails, a markdown file in a folder,
// the root files, and another workflow or the check's own workflow changing between the tested commit and the wanted one.


const REPO = "o/r";
const TOKEN = "test-token";

const base = {
  "Cargo.toml": '[workspace]\nmembers = ["crates/*"]\n',
  "ci/gate.config.json": "{}\n",
  "ci/known-red.json": "{}\n",
  "scripts/ci/check.mjs": "export {};\n",
  [WORKFLOW]: "name: publish crate owner\n",
};

/** A crate x with no dependencies. */
const crateX = {
  "crates/x/Cargo.toml": '[package]\nname = "x"\nversion = "0.2.0"\nedition = "2021"\n\n[dependencies]\n',
  "crates/x/src/lib.rs": "pub fn value() -> u32 { 1 }\n",
};

/**
 * A fetch that answers as GitHub does for one check run: its workflow path, its title, the commit it started from (head), and its jobs.
 * `title` names the commit the check tested.
 */
function fetchFor({ title, head = title, jobs = [{ name: "check (x)", conclusion: "success" }], workflow = WORKFLOW }) {
  return async (url) => {
    const body = new URL(url).pathname.endsWith("/jobs")
      ? { total_count: jobs.length, jobs }
      : { repository: { full_name: REPO }, path: workflow, display_title: `publish-crate-owner check @ ${title}: x`, head_sha: head };
    return { ok: true, status: 200, json: async () => body };
  };
}

/** The proof for crate x from `commit`, from one run that tested `title` and started from `head`. */
function prove(dir, { commit: wanted, title, head, jobs, workflow }) {
  return proveCrate({ root: dir, commit: wanted, crate: "x", runIds: ["1"], repo: REPO, api: "https://api.invalid", token: TOKEN, fetchImpl: fetchFor({ title, head, jobs, workflow }) });
}

test("a git that fails while the sources of a crate are read is a refusal that names the git command, not an empty reading", async () => {
  const { dir, sha: first } = repo({ ...base, ...crateX, "crates/other/data.txt": "one\n" });
  const second = commit(dir, { "crates/other/data.txt": "two\n" });
  // The tree of crates/x is the same at both commits, so the diff does not read it; deleting it makes the listing of crates/x fail.
  const tree = git(dir, ["rev-parse", `${first}:crates/x`]);
  fs.rmSync(path.join(dir, ".git", "objects", tree.slice(0, 2), tree.slice(2)));
  await assert.rejects(prove(dir, { commit: second, title: first }), (error) => /git ls-tree/.test(error.message));
});

test("a changed file at the root that is not markdown counts for every crate: it is refused and named", async () => {
  const { dir, sha: first } = repo({ ...base, ...crateX, "NOTES.txt": "one\n" });
  const second = commit(dir, { "NOTES.txt": "two\n" });
  await assert.rejects(prove(dir, { commit: second, title: first }), (error) => error.message.includes("NOTES.txt"));
});

test("a markdown file in a folder that is not docs counts for every crate: it is refused and named", async () => {
  const { dir, sha: first } = repo({ ...base, ...crateX, "ax/skills/notes.md": "one\n" });
  const second = commit(dir, { "ax/skills/notes.md": "two\n" });
  await assert.rejects(prove(dir, { commit: second, title: first }), (error) => error.message.includes("ax/skills/notes.md"));
});

test("a markdown file at the root and a file in docs do not count: the pass is accepted", async () => {
  const { dir, sha: first } = repo({ ...base, ...crateX, "README.md": "one\n", "docs/guide.md": "one\n" });
  const second = commit(dir, { "README.md": "two\n", "docs/guide.md": "two\n" });
  assert.deepEqual(await prove(dir, { commit: second, title: first }), { commit: second, proofs: { linux: "1" } });
});

test("another workflow that changed between the tested commit and the wanted one does not count: the pass is accepted", async () => {
  const { dir, sha: first } = repo({ ...base, ...crateX });
  const second = commit(dir, { ".github/workflows/other.yml": "name: other\n" });
  assert.deepEqual(await prove(dir, { commit: second, title: first }), { commit: second, proofs: { linux: "1" } });
});

test("the check's own workflow that changed between the tested commit and the wanted one counts: it is refused and named", async () => {
  const { dir, sha: first } = repo({ ...base, ...crateX });
  const second = commit(dir, { [WORKFLOW]: "name: changed\n" });
  // The branch is the wanted commit itself, so only the tested commit's code is compared, and that comparison must see the workflow.
  await assert.rejects(prove(dir, { commit: second, title: first, head: second }), (error) => error.message.includes(WORKFLOW));
});

test("a changed file in ci/ that is neither known-red nor a tested input is configuration of the tests: it is refused and named", async () => {
  const { dir, sha: first } = repo({ ...base, ...crateX, "ci/other.json": "{}\n" });
  const second = commit(dir, { "ci/other.json": '{"x": 1}\n' });
  await assert.rejects(prove(dir, { commit: second, title: first }), (error) => error.message.includes("ci/other.json is configuration of the tests"));
});

test("a crate name that is not a folder name is refused before the commit or the runs are read", async () => {
  const { dir } = repo({ ...base, ...crateX });
  await assert.rejects(proveCrate({ root: dir, commit: "not-a-sha", crate: "a/b", runIds: ["1"], repo: REPO, token: TOKEN }), /not a crate name/);
});

test("a publication with no crate is refused: nothing is proved", async () => {
  const { dir, sha } = repo({ ...base, ...crateX });
  await assert.rejects(proveCrates({ root: dir, commit: sha, crates: [], runIds: ["1"], repo: REPO, token: TOKEN, fetchImpl: fetchFor({ title: sha }) }), /no crate named/);
});

test("the command: a missing commit, crate or run id is usage with exit 2, each on its own", async () => {
  const { dir, sha } = repo({ ...base, ...crateX });
  const errors = [];
  const usage = (args) => main(args, { env: {}, root: dir, err: (text) => errors.push(text), out: () => {} });
  assert.equal(await usage(["--", "x", "1"]), 2, "no commit");
  assert.equal(await usage([sha, "--", "1"]), 2, "no crate");
  assert.equal(await usage([sha, "x", "--"]), 2, "no run id");
  assert.equal(errors.length, 3);
});
