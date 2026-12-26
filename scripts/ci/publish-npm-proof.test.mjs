// publish-npm-proof: an npm package is published only with a passed check of that package from a named run of publish-npm-owner.yml,
// and nothing that counts may differ between the tested commit and the one to publish. Each case builds a real git repository with real
// commits; the GitHub API is a local server that answers as the real one does, refusals included.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import http from "node:http";
import os from "node:os";
import path from "node:path";
import test, { after } from "node:test";
import { checkJobName, countingDifference, main, outsideReads, proveNpmPackage, WORKFLOW } from "./publish-npm-proof.mjs";

const REPO = "bogusyogi/rightkit";
const PKG = "packages/fx-npm";
const made = [];
after(() => { for (const dir of made) fs.rmSync(dir, { recursive: true, force: true }); });
const tmp = (prefix) => { const dir = fs.mkdtempSync(path.join(os.tmpdir(), prefix)); made.push(dir); return dir; };

function git(dir, ...args) {
  const result = spawnSync("git", ["-C", dir, "-c", "user.name=stand-in", "-c", "user.email=stand-in@example.invalid", ...args], { encoding: "utf8" });
  assert.equal(result.status, 0, `git ${args.join(" ")}: ${result.stderr}`);
  return result.stdout.trim();
}

/** A commit of the given files on top of the repository's head. */
function commit(dir, files, message) {
  for (const [file, text] of Object.entries(files)) {
    fs.mkdirSync(path.dirname(path.join(dir, file)), { recursive: true });
    fs.writeFileSync(path.join(dir, file), text);
  }
  git(dir, "add", "-A");
  git(dir, "commit", "-q", "-m", message);
  return git(dir, "rev-parse", "HEAD");
}

const BASE = {
  "package.json": JSON.stringify({ name: "root", private: true }),
  "pnpm-workspace.yaml": "packages:\n  - packages/*\n",
  "pnpm-lock.yaml": "lockfileVersion: 9\n",
  "packages/fx-npm/package.json": JSON.stringify({ name: "@rightkit/fx-npm", version: "1.0.0", dependencies: { "@rightkit/fx-dep": "workspace:*" } }),
  "packages/fx-npm/index.js": "export const a = 1;\n",
  "packages/fx-dep/package.json": JSON.stringify({ name: "@rightkit/fx-dep", version: "1.0.0" }),
  "packages/fx-dep/index.js": "export const d = 1;\n",
  "packages/fx-other/package.json": JSON.stringify({ name: "@rightkit/fx-other", version: "1.0.0" }),
  "packages/fx-other/index.js": "export const o = 1;\n",
  "packages/fx-notes/readme.md": "a folder with no package.json\n",
  "scripts/ci/tool.mjs": "export const t = 1;\n",
  ".github/workflows/publish-npm-owner.yml": "name: stand-in\n",
  "docs/readme.md": "one\n",
  "scripts/ci/pack-npm.sh": "#!/usr/bin/env bash\nnode scripts/ci/publish-pins.mjs \"$name\"\n",
  "scripts/ci/publish-pins.mjs": "import { publishPinProblems } from \"../preflight.mjs\";\nimport { readFileSync } from \"node:fs\";\nexport const inventory = readFileSync(\"ci/consumer-recipes.json\", \"utf8\");\nexport const problems = publishPinProblems();\n",
  "scripts/preflight.mjs": "import { x } from \"../packages/release/gate-x.mjs\";\nexport function publishPinProblems() { return [x]; }\n",
  "packages/release/gate-x.mjs": "export const x = 1;\n",
  "ci/consumer-recipes.json": "{}\n",
};

/** A repository whose head is the tested commit; returns its dir and that commit. */
function repository() {
  const dir = tmp("rk-npm-proof-");
  git(dir, "init", "-q", "-b", "main");
  return { dir, tested: commit(dir, BASE, "base") };
}

const checkRun = (sha, overrides = {}) => ({
  head_sha: sha,
  path: WORKFLOW,
  title: `publish-npm-owner check @ ${sha}: ${PKG}`,
  jobs: [{ name: checkJobName(PKG), conclusion: "success" }],
  ...overrides,
});

const PAGE = 100;

/**
 * The GitHub API as the real one answers for the runs named in `runs` (run id -> run), with its jobs. A request without the stand-in
 * token is answered 401; a run with `status` is answered with that status; jobs come PAGE to a page, as the API lists them;
 * `repository` overrides the run's repository (null omits it).
 */
async function serve(runs, body) {
  const server = http.createServer((req, res) => {
    const send = (status, value) => { res.writeHead(status, { "content-type": "application/json" }); res.end(JSON.stringify(value)); };
    if (req.headers.authorization !== "Bearer stand-in-token") return send(401, { message: "Bad credentials" });
    const url = new URL(req.url ?? "/", "http://stand-in.invalid");
    const match = /^\/repos\/([^/]+\/[^/]+)\/actions\/runs\/(\d+)(\/jobs)?$/.exec(url.pathname);
    const run = match && match[1] === REPO && runs[match[2]];
    if (!run) return send(404, { message: "Not Found" });
    if (run.status) return send(run.status, { message: "stand-in failure" });
    if (match[3]) {
      const page = Number(url.searchParams.get("page") ?? "1");
      return send(200, { total_count: run.totalCount ?? run.jobs.length, jobs: run.jobs.slice((page - 1) * PAGE, page * PAGE) });
    }
    const repository = run.repository === undefined ? { full_name: REPO } : run.repository;
    return send(200, { id: Number(match[2]), head_sha: run.head_sha, path: run.path, ...(repository ? { repository } : {}), display_title: run.title });
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  try {
    return await body(`http://127.0.0.1:${server.address().port}`);
  } finally {
    await new Promise((resolve) => server.close(resolve));
  }
}

/** Proves the package from `wanted` against the runs named `runIds`. */
const prove = (dir, wanted, runs, runIds = ["7"]) => serve(runs, (api) => proveNpmPackage({
  root: dir, commit: wanted, packageDir: PKG, runIds, repo: REPO, api, token: "stand-in-token", fetchImpl: fetch, systems: ["linux"],
}));

test("the check's job is named as the package is, and a package folder is required", () => {
  assert.equal(checkJobName("packages/fx-npm"), "check (packages/fx-npm)");
  assert.throws(() => checkJobName("fx-npm"), /not a package folder/);
  assert.throws(() => checkJobName("packages/../x"), /not a package folder/);
});

test("accepted: a passed check of this package, and nothing that counts differs (the commit changed only docs)", async () => {
  const { dir, tested } = repository();
  const wanted = commit(dir, { "docs/readme.md": "two\n" }, "docs");
  const result = await prove(dir, wanted, { 7: checkRun(tested) });
  assert.deepEqual(result, { commit: wanted, run: "7" });
});

test("accepted: the same code from another commit, where only an unneeded package changed", async () => {
  const { dir, tested } = repository();
  const wanted = commit(dir, { "packages/fx-other/index.js": "export const o = 2;\n" }, "other package");
  assert.deepEqual(await prove(dir, wanted, { 7: checkRun(tested) }), { commit: wanted, run: "7" });
});

test("accepted: the second named run passes where the first is red", async () => {
  const { dir, tested } = repository();
  const wanted = commit(dir, { "docs/readme.md": "two\n" }, "docs");
  const runs = { 7: checkRun(tested, { jobs: [{ name: checkJobName(PKG), conclusion: "failure" }] }), 8: checkRun(tested) };
  assert.deepEqual(await prove(dir, wanted, runs, ["7", "8"]), { commit: wanted, run: "8" });
});

test("refused: no run named", async () => {
  const { dir, tested } = repository();
  await assert.rejects(prove(dir, tested, {}, []), /run ids must be numbers/);
});

test("refused: the check's job is red, cancelled, skipped, or absent", async () => {
  const { dir, tested } = repository();
  const wanted = commit(dir, { "docs/readme.md": "two\n" }, "docs");
  for (const [conclusion, pattern] of [["failure", /is failure/], ["cancelled", /is cancelled/], ["skipped", /is skipped/]]) {
    await assert.rejects(prove(dir, wanted, { 7: checkRun(tested, { jobs: [{ name: checkJobName(PKG), conclusion }] }) }), pattern, conclusion);
  }
  await assert.rejects(prove(dir, wanted, { 7: checkRun(tested, { jobs: [{ name: "check (packages/fx-other)", conclusion: "success" }] }) }), /has no job "check \(packages\/fx-npm\)"/);
});

test("refused: a run of the crate workflow is no proof of an npm package", async () => {
  const { dir, tested } = repository();
  const wanted = commit(dir, { "docs/readme.md": "two\n" }, "docs");
  await assert.rejects(prove(dir, wanted, { 7: checkRun(tested, { path: ".github/workflows/publish-crate-owner.yml" }) }), /runs \.github\/workflows\/publish-crate-owner\.yml/);
});

test("refused: a run that checked another package, or was not a check", async () => {
  const { dir, tested } = repository();
  const wanted = commit(dir, { "docs/readme.md": "two\n" }, "docs");
  const other = { 7: checkRun(tested, { title: `publish-npm-owner check @ ${tested}: packages/fx-other` }) };
  await assert.rejects(prove(dir, wanted, other), /checks packages\/fx-other, not packages\/fx-npm/);
  const publication = { 7: checkRun(tested, { title: `publish-npm-owner publish @ ${tested}: ${PKG}` }) };
  await assert.rejects(prove(dir, wanted, publication), /not publish-npm-owner check @ <commit>: <package>/);
});

test("refused: a run that published, even when it passed", async () => {
  const { dir, tested } = repository();
  const wanted = commit(dir, { "docs/readme.md": "two\n" }, "docs");
  const published = checkRun(tested, { jobs: [{ name: checkJobName(PKG), conclusion: "success" }, { name: "publish", conclusion: "success" }] });
  await assert.rejects(prove(dir, wanted, { 7: published }), /publishes: its job "publish" is success/);
});

test("refused: a difference that counts, between the tested commit and the one to publish", async () => {
  const cases = [
    ["the package's own folder", { "packages/fx-npm/index.js": "export const a = 2;\n" }, /packages\/fx-npm\/index\.js/],
    ["a workspace package it needs", { "packages/fx-dep/index.js": "export const d = 2;\n" }, /packages\/fx-dep\/index\.js/],
    ["pnpm-lock.yaml", { "pnpm-lock.yaml": "lockfileVersion: 9\n# changed\n" }, /pnpm-lock\.yaml/],
    ["the root package.json", { "package.json": JSON.stringify({ name: "root", private: true, scripts: {} }) }, /package\.json/],
    ["pnpm-workspace.yaml", { "pnpm-workspace.yaml": "packages:\n  - packages/*\n  - tools/*\n" }, /pnpm-workspace\.yaml/],
    ["scripts/ci", { "scripts/ci/tool.mjs": "export const t = 2;\n" }, /scripts\/ci\/tool\.mjs/],
    ["the workflow file", { ".github/workflows/publish-npm-owner.yml": "name: changed\n" }, /publish-npm-owner\.yml/],
  ];
  for (const [what, files, pattern] of cases) {
    const { dir, tested } = repository();
    const wanted = commit(dir, files, what);
    await assert.rejects(prove(dir, wanted, { 7: checkRun(tested) }), pattern, what);
  }
});

test("refused: the tools a check ran with differ from the commit it tested (its head branch changed scripts/ci)", async () => {
  const { dir, tested } = repository();
  const wanted = commit(dir, { "docs/readme.md": "two\n" }, "docs");
  git(dir, "checkout", "-q", "-b", "fix-tools", tested);
  const branch = commit(dir, { "scripts/ci/tool.mjs": "export const t = 3;\n" }, "branch tools");
  git(dir, "checkout", "-q", "main");
  await assert.rejects(prove(dir, wanted, { 7: checkRun(tested, { head_sha: branch }) }), /scripts\/ci\/tool\.mjs/);
});

test("refused: a package that the commit's ci/known-red.json lists is refused with the entry's reason, whatever its checks", async () => {
  const { dir, tested } = repository();
  const wanted = commit(dir, { "ci/known-red.json": `${JSON.stringify({ macos: { "packages/fx-npm": "red on macos since December" } })}\n` }, "known red");
  await assert.rejects(prove(dir, wanted, { 7: checkRun(tested) }), /packages\/fx-npm is listed in ci\/known-red\.json under macos \(packages\/fx-npm\): red on macos since December; a publication is refused/);
});

test("the command: usage is exit 2, a refusal is exit 1", async () => {
  const errors = [];
  assert.equal(await main([], { err: (text) => errors.push(text) }), 2);
  const { dir, tested } = repository();
  const wanted = commit(dir, { "pnpm-lock.yaml": "changed\n" }, "lock");
  const exit = await serve({ 7: checkRun(tested) }, (api) => main([wanted, PKG, "7"], {
    root: dir, env: { GITHUB_REPOSITORY: REPO, GITHUB_TOKEN: "stand-in-token", GITHUB_API_URL: api }, out: () => {}, err: (text) => errors.push(text),
  }));
  assert.equal(exit, 1);
  assert.match(errors.join(""), /pnpm-lock\.yaml/);
});

/** The exact refusal of a proof against one wanted commit, with the given problem of each named run. */
const noPassed = (wanted, ...problems) => `${PKG}: no passed check on ${wanted} for linux:\n${problems.join("\n")}`;
const docsCommit = (dir) => commit(dir, { "docs/readme.md": "two\n" }, "docs");

test("refused: a package folder of a wrong form is named, before any run is read", async () => {
  const { dir, tested } = repository();
  for (const folder of ["fx-npm", "packages/../x", "packages/Fx", "packages/fx-npm/"]) {
    await assert.rejects(
      proveNpmPackage({ root: dir, commit: tested, packageDir: folder, runIds: ["7"], repo: REPO, api: "http://127.0.0.1:9", token: "stand-in-token" }),
      { message: `not a package folder: ${JSON.stringify(folder)}` },
      folder,
    );
  }
});

test("refused: no token names GITHUB_TOKEN and reads no run", async () => {
  const { dir, tested } = repository();
  await assert.rejects(
    proveNpmPackage({ root: dir, commit: tested, packageDir: PKG, runIds: ["7"], repo: REPO, api: "http://127.0.0.1:9", token: "" }),
    { message: "no GitHub token: set GITHUB_TOKEN, which reads the checks" },
  );
});

test("refused: no repository names GITHUB_REPOSITORY and reads no run", async () => {
  const { dir, tested } = repository();
  await assert.rejects(
    proveNpmPackage({ root: dir, commit: tested, packageDir: PKG, runIds: ["7"], repo: "", api: "http://127.0.0.1:9", token: "stand-in-token" }),
    { message: "no repository: set GITHUB_REPOSITORY" },
  );
});

test("refused: a commit that is not a full sha, and a commit this checkout does not have", async () => {
  const { dir, tested } = repository();
  await assert.rejects(prove(dir, "HEAD", { 7: checkRun(tested) }), { message: 'not a full commit sha: "HEAD"' });
  const missing = "1".repeat(40);
  await assert.rejects(prove(dir, missing, { 7: checkRun(tested) }), { message: `not a commit of this checkout: ${missing}` });
});

test("refused: a run whose title names a commit this checkout does not have, says so for that run", async () => {
  const { dir, tested } = repository();
  const wanted = docsCommit(dir);
  const missing = "2".repeat(40);
  const run = checkRun(tested, { title: `publish-npm-owner check @ ${missing}: ${PKG}` });
  await assert.rejects(prove(dir, wanted, { 7: run }), { message: noPassed(wanted, `not a commit of this checkout: ${missing}`) });
});

test("refused: a run of another repository, and a run with no repository, each named", async () => {
  const { dir, tested } = repository();
  const wanted = docsCommit(dir);
  await assert.rejects(
    prove(dir, wanted, { 7: checkRun(tested, { repository: { full_name: "bogusyogi/other" } }) }),
    { message: noPassed(wanted, "run 7 belongs to bogusyogi/other, not bogusyogi/rightkit") },
  );
  await assert.rejects(
    prove(dir, wanted, { 7: checkRun(tested, { repository: null }) }),
    { message: noPassed(wanted, "run 7 belongs to no repository, not bogusyogi/rightkit") },
  );
});

test("refused: GitHub answering 401 or 500 is a refusal that names the status and the route", async () => {
  const { dir, tested } = repository();
  const wanted = docsCommit(dir);
  for (const status of [401, 500]) {
    const route = "/repos/bogusyogi/rightkit/actions/runs/7";
    await assert.rejects(
      prove(dir, wanted, { 7: checkRun(tested, { status }) }),
      { message: noPassed(wanted, `GitHub ${route} answered HTTP ${status}`) },
      String(status),
    );
  }
});

test("refused: a run without jobs, named as having none", async () => {
  const { dir, tested } = repository();
  const wanted = docsCommit(dir);
  await assert.rejects(prove(dir, wanted, { 7: checkRun(tested, { jobs: [] }) }), { message: noPassed(wanted, "run 7 has no jobs") });
});

test("accepted: the check's job is on the second page of a run's jobs", async () => {
  const { dir, tested } = repository();
  const wanted = docsCommit(dir);
  const filler = Array.from({ length: 100 }, (_, i) => ({ name: `lint ${i}`, conclusion: "success" }));
  const jobs = [...filler, { name: checkJobName(PKG), conclusion: "success" }];
  assert.deepEqual(await prove(dir, wanted, { 7: checkRun(tested, { jobs }) }), { commit: wanted, run: "7" });
});

test("refused: git that cannot read a tested commit's tree refuses the run with git's failure", async () => {
  const { dir, tested } = repository();
  const wanted = docsCommit(dir);
  const tree = git(dir, "rev-parse", `${tested}^{tree}`);
  fs.rmSync(path.join(dir, ".git", "objects", tree.slice(0, 2), tree.slice(2)));
  await assert.rejects(prove(dir, wanted, { 7: checkRun(tested) }), (error) => {
    assert.match(error.message, /^packages\/fx-npm: no passed check on [0-9a-f]{40} for linux:\ngit diff failed: \S/);
    return true;
  });
});

test("a dependency cycle between workspace packages ends, and the packages of the cycle count", async () => {
  const dir = tmp("rk-npm-proof-");
  git(dir, "init", "-q", "-b", "main");
  const tested = commit(dir, {
    ...BASE,
    "packages/fx-dep/package.json": JSON.stringify({ name: "@rightkit/fx-dep", version: "1.0.0", dependencies: { "@rightkit/fx-npm": "workspace:*" } }),
  }, "cycle");
  const wantedDocs = docsCommit(dir);
  await assert.doesNotReject(prove(dir, wantedDocs, { 7: checkRun(tested) }));
  const wantedDep = commit(dir, { "packages/fx-dep/index.js": "export const d = 2;\n" }, "dep in the cycle");
  await assert.rejects(prove(dir, wantedDep, { 7: checkRun(tested) }), (error) => {
    assert.match(error.message, /packages\/fx-dep\/index\.js/);
    return true;
  });
});

test("the commit the title names is compared with the one to publish, whatever the run started from", async () => {
  const { dir, tested } = repository();
  const wanted = commit(dir, { "pnpm-lock.yaml": "lockfileVersion: 9\n# changed\n" }, "lock");
  const run = checkRun(tested, { head_sha: wanted });
  await assert.rejects(prove(dir, wanted, { 7: run }), {
    message: noPassed(wanted, `run 7 (tested ${tested}, started from ${wanted}): these changed between ${tested.slice(0, 12)} and ${wanted.slice(0, 12)}: pnpm-lock.yaml`),
  });
});

test("refused: a publication title is named with the form it must have", async () => {
  const { dir, tested } = repository();
  const wanted = docsCommit(dir);
  const title = `publish-npm-owner publish @ ${tested}: ${PKG}`;
  await assert.rejects(prove(dir, wanted, { 7: checkRun(tested, { title }) }), {
    message: noPassed(wanted, `run 7 has the title ${JSON.stringify(title)}, not publish-npm-owner check @ <commit>: <package>`),
  });
});

test("refused: a run that published names its job, with its conclusion", async () => {
  const { dir, tested } = repository();
  const wanted = docsCommit(dir);
  const jobs = [{ name: checkJobName(PKG), conclusion: "success" }, { name: "publish", conclusion: "in_progress" }];
  await assert.rejects(prove(dir, wanted, { 7: checkRun(tested, { jobs }) }), {
    message: noPassed(wanted, 'run 7 publishes: its job "publish" is in_progress'),
  });
});

test("refused: a check job that is absent is named, and one not finished says so", async () => {
  const { dir, tested } = repository();
  const wanted = docsCommit(dir);
  const absent = checkRun(tested, { jobs: [{ name: "lint", conclusion: "success" }] });
  await assert.rejects(prove(dir, wanted, { 7: absent }), { message: noPassed(wanted, `run 7 has no job "${checkJobName(PKG)}"`) });
  const unfinished = checkRun(tested, { jobs: [{ name: checkJobName(PKG), conclusion: null }] });
  await assert.rejects(prove(dir, wanted, { 7: unfinished }), { message: noPassed(wanted, `run 7: job "${checkJobName(PKG)}" is not finished`) });
});

test("the command: usage names its line and exits 2; a refusal names itself and exits 1", async () => {
  const errors = [];
  const quiet = { err: (text) => errors.push(text), out: () => {} };
  assert.equal(await main([], quiet), 2);
  assert.equal(errors.at(-1), "usage: publish-npm-proof.mjs <commit> <package> <run-id>...\n");
  assert.equal(await main([repository().tested, PKG], quiet), 2, "a run id is required");
  const { dir, tested } = repository();
  const noToken = await main([tested, PKG, "7"], { ...quiet, root: dir, env: { GITHUB_REPOSITORY: REPO } });
  assert.equal(noToken, 1);
  assert.equal(errors.at(-1), "publish-npm-proof: no GitHub token: set GITHUB_TOKEN, which reads the checks\n");
  const noRepo = await main([tested, PKG, "7"], { ...quiet, root: dir, env: { GITHUB_TOKEN: "stand-in-token" } });
  assert.equal(noRepo, 1);
  assert.equal(errors.at(-1), "publish-npm-proof: no repository: set GITHUB_REPOSITORY\n");
});

test("outside reads: the packing's script is followed to the files it runs, imports and reads, and only those are named", () => {
  const { dir, tested } = repository();
  assert.deepEqual([...outsideReads(dir, tested)].sort(), ["ci/consumer-recipes.json", "packages/release/gate-x.mjs", "scripts/preflight.mjs"]);
});

test("refused: a file the packing imports or reads outside scripts/ci, followed through an import, is a difference that counts", async () => {
  const cases = [
    ["an import of the packing's script", { "scripts/preflight.mjs": "export function publishPinProblems() { return [1]; }\n" }, /scripts\/preflight\.mjs/],
    ["an import of an import", { "packages/release/gate-x.mjs": "export const x = 2;\n" }, /packages\/release\/gate-x\.mjs/],
    ["a file the packing reads", { "ci/consumer-recipes.json": "{\"changed\": true}\n" }, /ci\/consumer-recipes\.json/],
  ];
  for (const [what, files, pattern] of cases) {
    const { dir, tested } = repository();
    const wanted = commit(dir, files, what);
    await assert.rejects(prove(dir, wanted, { 7: checkRun(tested) }), pattern, what);
  }
});

test("accepted: a file outside scripts/ci that the packing does not read changes, and the proof stands", async () => {
  const { dir, tested } = repository();
  const wanted = commit(dir, { "scripts/unrelated.mjs": "export const u = 2;\n" }, "unrelated");
  assert.deepEqual(await prove(dir, wanted, { 7: checkRun(tested) }), { commit: wanted, run: "7" });
});

// The package's own files import two files outside its folder, the second through the first.
const IMPORTING = {
  "packages/fx-npm/inventory.mjs": 'import { g } from "../../scripts/generate-index.mjs";\nexport const i = g;\n',
  "scripts/generate-index.mjs": 'import { h } from "./helper.mjs";\nexport const g = h;\n',
  "scripts/helper.mjs": "export const h = 1;\n",
};

test("refused: a file outside the package that its own source imports changes, and so does one it imports in turn: each is named", async () => {
  const cases = [
    ["an import of the package's own file", { "scripts/generate-index.mjs": 'import { h } from "./helper.mjs";\nexport const g = h + 1;\n' }, /scripts\/generate-index\.mjs/],
    ["an import followed through another import", { "scripts/helper.mjs": "export const h = 2;\n" }, /scripts\/helper\.mjs/],
  ];
  for (const [what, files, pattern] of cases) {
    const { dir } = repository();
    const base = commit(dir, IMPORTING, "imports");
    const wanted = commit(dir, files, what);
    await assert.rejects(prove(dir, wanted, { 7: checkRun(base) }), pattern, what);
  }
});

test("accepted: a file outside the package that no import of the package reaches changes, and the proof stands", async () => {
  const { dir } = repository();
  const tested = commit(dir, IMPORTING, "imports");
  const wanted = commit(dir, { "scripts/unrelated-two.mjs": "export const u = 2;\n" }, "unrelated");
  assert.deepEqual(await prove(dir, wanted, { 7: checkRun(tested) }), { commit: wanted, run: "7" });
});

test("a job name is refused for a system that is not one of the three, and the name is named", () => {
  assert.throws(() => checkJobName(PKG, "freebsd"), /unknown system "freebsd"/);
});

test("an import cycle between files outside the package ends: each file is read once, and the one that changed counts", () => {
  const { dir, tested } = repository();
  // BASE already has scripts/preflight.mjs importing gate-x.mjs; this makes gate-x import preflight back: a cycle.
  const cyclic = commit(dir, { "packages/release/gate-x.mjs": 'import { publishPinProblems } from "../../scripts/preflight.mjs";\nexport const x = 2;\n' }, "cycle");
  assert.match(countingDifference(dir, tested, cyclic, PKG), /packages\/release\/gate-x\.mjs/);
});

test("a packing script that is not at the commit reads as no outside file, and does not fail", () => {
  const { dir, tested } = repository();
  assert.deepEqual([...outsideReads(dir, tested, ["scripts/ci/absent.sh"])], []);
});

test("refused: a package listed in ci/known-red.json by its package name is refused with the entry's reason, whatever its checks", async () => {
  const { dir, tested } = repository();
  const wanted = commit(dir, { "ci/known-red.json": `${JSON.stringify({ macos: { "@rightkit/fx-npm": "red by name" } })}\n` }, "known red by name");
  await assert.rejects(prove(dir, wanted, { 7: checkRun(tested) }), /is listed in ci\/known-red\.json under macos \(@rightkit\/fx-npm\): red by name; a publication is refused/);
});

test("refused: a run whose jobs page is empty while GitHub counts more jobs is refused as having none, and the reading stops", async () => {
  const { dir, tested } = repository();
  const wanted = docsCommit(dir);
  await assert.rejects(prove(dir, wanted, { 7: checkRun(tested, { jobs: [], totalCount: 3 }) }), { message: noPassed(wanted, "run 7 has no jobs") });
}, { timeout: 20000 });

test("the command: a missing commit or a missing package is usage with exit 2, each on its own", async () => {
  const errors = [];
  const usage = (args) => main(args, { env: {}, err: (text) => errors.push(text), out: () => {} });
  const sha = "c".repeat(40);
  assert.equal(await usage(["", PKG, "7"]), 2, "no commit");
  assert.equal(await usage([sha, "", "7"]), 2, "no package");
  assert.equal(await usage([sha, PKG]), 2, "no run");
  assert.equal(errors.length, 3);
});

test("the title form: a check names its commit first and the package after it, within the first 120 characters of a long run", async () => {
  const { dir, tested } = repository();
  const wanted = docsCommit(dir);
  const title = `publish-npm-owner check @ ${tested}: ${PKG}`;
  assert.deepEqual(await prove(dir, wanted, { 7: checkRun(tested) }), { commit: wanted, run: "7" });
  assert.ok(title.indexOf(tested) < 120, "the commit lies within the first 120 characters");
});
